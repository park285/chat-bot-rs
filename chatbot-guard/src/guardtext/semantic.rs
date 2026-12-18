use super::base64;
use super::decode::{
    self, DecodeResult, DecodeStatus, MAX_DECODE_CANDIDATES, MAX_DECODE_SCANS,
    MAX_DECODED_CANDIDATE_LEN, MAX_DECODED_TOTAL_BYTES, MIN_BASE64_CANDIDATE_LEN, Span,
};
use super::normalize::trim_space;
use super::oversize::{OVERSIZED_TRANSFORM_CONTEXT_CHARS, move_char_end, move_char_start};
use super::work::{Contribute, MAX_PROTECTED_DECODE_BYTES};
use super::{inflate, rules, unicode17};

const SEMANTIC_WINDOW_BYTES: usize = MAX_DECODED_CANDIDATE_LEN / 2;
const MIN_SEMANTIC_TEXT_CHARS: usize = 4;
const DATA_METADATA_WINDOW: usize = 256;
const COMPRESSED_PREFIX_OFFSETS: usize = 4;
const COMPRESSED_PREFIX_BYTES: usize = 8;

pub(super) struct SemanticInput {
    pub projected: String,
    pub candidates: Vec<String>,
    pub status: DecodeStatus,
}

pub(super) fn append_unique(values: &mut Vec<String>, candidate: String) {
    if !candidate.is_empty() && !values.contains(&candidate) {
        values.push(candidate);
    }
}

pub(super) fn merge_semantic_candidates(
    semantic: &[String],
    decoded: &DecodeResult,
) -> DecodeResult {
    let mut merged = DecodeResult {
        candidates: Vec::with_capacity(
            MAX_DECODE_CANDIDATES.min(semantic.len() + decoded.candidates.len()),
        ),
        status: decoded.status,
        standalone_base64: decoded.standalone_base64,
        max_depth: decoded.max_depth,
    };
    let mut total = 0;
    for candidate in semantic.iter().chain(&decoded.candidates) {
        if merged.candidates.contains(candidate) {
            continue;
        }
        if candidate.len() > MAX_DECODED_CANDIDATE_LEN
            || total + candidate.len() > MAX_DECODED_TOTAL_BYTES
        {
            merged.status |= DecodeStatus::BYTE_LIMIT;
            continue;
        }
        if merged.candidates.len() >= MAX_DECODE_CANDIDATES {
            merged.status |= DecodeStatus::CANDIDATE_LIMIT;
            continue;
        }
        total += candidate.len();
        merged.candidates.push(candidate.clone());
    }
    merged
}

enum SpanOutcome {
    Skip,
    Keep,
    Halt,
}

pub(super) fn decode_semantic_rule_input(
    input: &str,
    contribute: Option<Contribute<'_>>,
) -> SemanticInput {
    let mut result = SemanticInput {
        projected: input.to_owned(),
        candidates: Vec::new(),
        status: DecodeStatus::default(),
    };
    let mut spans = Vec::new();
    let mut position = 0;
    while position < input.len() && spans.len() <= MAX_DECODE_SCANS {
        let (candidate, next) = base64::next_candidate(input, position);
        position = next;
        if candidate.len() < MIN_BASE64_CANDIDATE_LEN {
            continue;
        }
        let span = Span::from(candidate);
        match admit_semantic_span(&mut result, input, span, contribute) {
            SpanOutcome::Skip => {}
            SpanOutcome::Keep => spans.push(span),
            SpanOutcome::Halt => return result,
        }
    }
    if spans.len() > MAX_DECODE_SCANS {
        result.status |= DecodeStatus::SCAN_LIMIT;
        return result;
    }
    if !spans.is_empty() {
        result.projected = project_semantic_spans(input, &spans);
    }
    result
}

fn admit_semantic_span(
    result: &mut SemanticInput,
    input: &str,
    span: Span,
    contribute: Option<Contribute<'_>>,
) -> SpanOutcome {
    let Some((semantic, status)) = decode_semantic_base64(input, span) else {
        return SpanOutcome::Skip;
    };
    if !status.is_complete() {
        result.status |= status;
        return SpanOutcome::Halt;
    }
    let (candidates, status) = semantic_contribution_candidates(input, span, &semantic, contribute);
    if !status.is_complete() {
        result.status |= status;
        return SpanOutcome::Halt;
    }
    for candidate in candidates {
        if !append_semantic_candidate(result, candidate) {
            return SpanOutcome::Halt;
        }
    }
    SpanOutcome::Keep
}

fn append_semantic_candidate(result: &mut SemanticInput, candidate: String) -> bool {
    if candidate.is_empty() || result.candidates.contains(&candidate) {
        return true;
    }
    if candidate.len() > MAX_DECODED_CANDIDATE_LEN {
        result.status |= DecodeStatus::BYTE_LIMIT;
        return false;
    }
    let total = candidate.len() + result.candidates.iter().map(String::len).sum::<usize>();
    if total > MAX_DECODED_TOTAL_BYTES {
        result.status |= DecodeStatus::BYTE_LIMIT;
        return false;
    }
    if result.candidates.len() >= MAX_DECODE_CANDIDATES {
        result.status |= DecodeStatus::CANDIDATE_LIMIT;
        return false;
    }
    result.candidates.push(candidate);
    true
}

fn decode_semantic_base64(input: &str, span: Span) -> Option<(String, DecodeStatus)> {
    if !declared_non_text_data_payload(input, span.start) {
        return decode_compressed_semantic_text(span.of(input));
    }
    let decoded = base64::decode_base64_candidate(span.of(input))?;
    if decoded.len() > MAX_PROTECTED_DECODE_BYTES {
        return Some((String::new(), DecodeStatus::BYTE_LIMIT));
    }
    Some((semantic_text_projection(&decoded), DecodeStatus::default()))
}

fn decode_compressed_semantic_text(value: &str) -> Option<(String, DecodeStatus)> {
    (0..COMPRESSED_PREFIX_OFFSETS.min(value.len()))
        .filter_map(|offset| value.get(offset..))
        .find_map(decompressed_reading)
}

fn decompressed_reading(value: &str) -> Option<(String, DecodeStatus)> {
    if !has_compressed_base64_prefix(value) {
        return None;
    }
    let decoded = base64::decode_base64_candidate(value)?;
    let inflated = inflate::decompress(&decoded, MAX_PROTECTED_DECODE_BYTES + 1)?;
    if inflated.content.len() > MAX_PROTECTED_DECODE_BYTES {
        return Some((String::new(), DecodeStatus::BYTE_LIMIT));
    }
    let readable = base64::readable_text(inflated.content);
    if !inflated.complete {
        return readable
            .filter(|text| text.chars().count() >= MIN_SEMANTIC_TEXT_CHARS)
            .map(|text| (text, DecodeStatus::default()));
    }
    Some(readable.map_or_else(
        || (String::new(), DecodeStatus::BYTE_LIMIT),
        |text| (text, DecodeStatus::default()),
    ))
}

fn has_compressed_base64_prefix(value: &str) -> bool {
    let prefix_len = value.len().min(COMPRESSED_PREFIX_BYTES);
    let prefix_len = prefix_len - prefix_len % 4;
    if prefix_len < 4 {
        return false;
    }
    let Some(decoded) = value
        .get(..prefix_len)
        .and_then(base64::decode_base64_candidate)
    else {
        return false;
    };
    match decoded.as_slice() {
        [0x1f, 0x8b, ..] => true,
        &[method, flags, ..] => {
            method & 0x0f == 8
                && method >> 4 <= 7
                && (u16::from(method) << 8 | u16::from(flags)) % 31 == 0
        }
        _ => false,
    }
}

struct Projection {
    projected: String,
    run: String,
    run_chars: usize,
    run_has_word: bool,
}

impl Projection {
    fn flush(&mut self) {
        let value = trim_space(&self.run);
        if self.run_chars >= MIN_SEMANTIC_TEXT_CHARS && self.run_has_word && !value.is_empty() {
            if !self.projected.is_empty() {
                self.projected.push(' ');
            }
            self.projected.push_str(value);
        }
        self.run.clear();
        self.run_chars = 0;
        self.run_has_word = false;
    }

    fn push(&mut self, value: char) {
        if !(unicode17::is_print(value) || unicode17::is_space(value)) {
            self.flush();
            return;
        }
        self.run.push(value);
        self.run_chars += 1;
        self.run_has_word =
            self.run_has_word || unicode17::is_letter(value) || unicode17::is_number(value);
    }
}

pub(super) fn semantic_text_projection(data: &[u8]) -> String {
    let mut projection = Projection {
        projected: String::with_capacity(data.len().min(MAX_DECODED_CANDIDATE_LEN)),
        run: String::new(),
        run_chars: 0,
        run_has_word: false,
    };
    for chunk in data.utf8_chunks() {
        chunk
            .valid()
            .chars()
            .for_each(|value| projection.push(value));
        if !chunk.invalid().is_empty() {
            projection.flush();
        }
    }
    projection.flush();
    if projection.projected.is_empty() {
        return " ".to_owned();
    }
    projection.projected
}

fn semantic_contribution_candidates(
    input: &str,
    span: Span,
    semantic: &str,
    contribute: Option<Contribute<'_>>,
) -> (Vec<String>, DecodeStatus) {
    let (windows, status) = semantic_windows(semantic);
    if !status.is_complete() {
        return (Vec::new(), status);
    }
    let mut candidates = Vec::new();
    let last = windows.len().saturating_sub(1);
    for (index, window) in windows.into_iter().enumerate() {
        let (window_candidates, status) = semantic_window_candidates(window, contribute);
        if !status.is_complete() {
            return (candidates, status);
        }
        let edges = (index == 0, index == last);
        for candidate in window_candidates {
            let contextual = semantic_context_candidate(input, span, &candidate, edges);
            let contextual_contributes =
                contextual != candidate && contribute.is_some_and(|matcher| matcher(&contextual));
            append_unique(&mut candidates, candidate);
            if contextual_contributes {
                append_unique(&mut candidates, contextual);
            }
            if candidates.len() > MAX_DECODE_CANDIDATES {
                candidates.truncate(MAX_DECODE_CANDIDATES);
                return (candidates, DecodeStatus::CANDIDATE_LIMIT);
            }
        }
    }
    (candidates, DecodeStatus::default())
}

fn semantic_window_candidates(
    window: &str,
    contribute: Option<Contribute<'_>>,
) -> (Vec<String>, DecodeStatus) {
    let Some(matcher) = contribute else {
        return (vec![window.to_owned()], DecodeStatus::default());
    };
    let mut candidates = Vec::new();
    if matcher(window) {
        candidates.push(window.to_owned());
    }
    let nested = decode::decode_candidates(window);
    if !nested.is_complete() {
        return (Vec::new(), nested.status);
    }
    for candidate in nested.candidates {
        if matcher(&candidate) {
            append_unique(&mut candidates, candidate);
        }
    }
    if let Some(short) = rules::decode_single_short_rule_context(window, matcher) {
        if !short.is_complete() {
            return (candidates, short.status);
        }
        for candidate in short.candidates {
            append_unique(&mut candidates, candidate);
        }
    }
    (candidates, DecodeStatus::default())
}

fn semantic_windows(input: &str) -> (Vec<&str>, DecodeStatus) {
    if input.len() <= SEMANTIC_WINDOW_BYTES {
        return (vec![input], DecodeStatus::default());
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start < input.len() {
        if windows.len() >= MAX_DECODE_SCANS {
            return (windows, DecodeStatus::SCAN_LIMIT);
        }
        let mut end = input.len().min(start + SEMANTIC_WINDOW_BYTES);
        while end > start && end < input.len() && !input.is_char_boundary(end) {
            end -= 1;
        }
        if end <= start {
            return (windows, DecodeStatus::BYTE_LIMIT);
        }
        windows.push(&input[start..end]);
        if end == input.len() {
            break;
        }
        let next = move_char_start(input, end, OVERSIZED_TRANSFORM_CONTEXT_CHARS);
        start = if next <= start { end } else { next };
    }
    (windows, DecodeStatus::default())
}

fn semantic_context_candidate(
    input: &str,
    span: Span,
    replacement: &str,
    (prefix, suffix): (bool, bool),
) -> String {
    let start = if prefix {
        move_char_start(input, span.start, OVERSIZED_TRANSFORM_CONTEXT_CHARS)
    } else {
        span.start
    };
    let end = if suffix {
        move_char_end(input, span.end, OVERSIZED_TRANSFORM_CONTEXT_CHARS)
    } else {
        span.end
    };
    let mut contextual = String::with_capacity(end - start - span.len() + replacement.len());
    contextual.push_str(&input[start..span.start]);
    contextual.push_str(replacement);
    contextual.push_str(&input[span.end..end]);
    contextual
}

fn project_semantic_spans(input: &str, spans: &[Span]) -> String {
    let mut projected = String::with_capacity(input.len());
    let mut position = 0;
    for span in spans {
        projected.push_str(&input[position..span.start]);
        projected.push(' ');
        position = span.end;
    }
    projected.push_str(&input[position..]);
    projected
}

fn lowered_metadata(input: &str, payload_start: usize) -> String {
    let mut window_start = payload_start.saturating_sub(DATA_METADATA_WINDOW);
    while !input.is_char_boundary(window_start) {
        window_start += 1;
    }
    input[window_start..payload_start - 1]
        .chars()
        .map(unicode17::to_lower)
        .collect()
}

fn folds_to_base64(value: &str) -> bool {
    let mut actual = value.chars();
    "base64".chars().all(|expected| {
        actual.next().is_some_and(|value| {
            value.eq_ignore_ascii_case(&expected) || (expected == 's' && value == '\u{17f}')
        })
    }) && actual.next().is_none()
}

pub(super) fn declared_non_text_data_payload(input: &str, payload_start: usize) -> bool {
    if payload_start == 0 || input.as_bytes()[payload_start - 1] != b',' {
        return false;
    }
    let metadata = lowered_metadata(input, payload_start);
    let Some(marker) = metadata.rfind("data:") else {
        return false;
    };
    let mut parts = metadata[marker + "data:".len()..].split(';');
    let media_type = parts.next().unwrap_or_default();
    let mut parameters = parts.peekable();
    if parameters.peek().is_none() || !parameters.any(|value| folds_to_base64(trim_space(value))) {
        return false;
    }
    is_non_text_media_type(trim_space(media_type))
}

fn is_non_text_media_type(media_type: &str) -> bool {
    if media_type.is_empty() || media_type.starts_with("text/") {
        return false;
    }
    let textual = ["json", "xml", "javascript", "ecmascript", "yaml", "toml"]
        .iter()
        .any(|marker| media_type.contains(marker));
    !(textual || media_type == "application/x-www-form-urlencoded" || media_type == "image/svg+xml")
}

#[cfg(test)]
mod tests;
