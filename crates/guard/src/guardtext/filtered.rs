use super::base64::{self, decode_readable};
use super::contribution::{
    Reading, contextual_match_surface, contextual_window_contribution,
    embedded_context_contributes, matching_contextual_decoded_contribution,
    matching_decoded_contribution_details, protected_decoded_contribution,
};
use super::data_uri::declared_non_text_data_payload;
use super::decode::{DecodeResult, MAX_DECODED_CANDIDATE_LEN};
use super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::scan::{MAX_DECODE_SCANS, Span};
use super::surface::looks_like_embedded_base64;
use super::work::{MAX_PROTECTED_DECODE_TRIES, Session, SpanContextSeen};

const MIN_PROTECTED_BASE64_LEN: usize = 4;
const URL_SEPARATORS: &[u8] = b"\t\n\r \"'<>[]{}?#";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Charge {
    PerAttempt,
    ReadableOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EmbeddedMode {
    ContextOnly,
    DirectOrContext,
}

#[derive(Clone, Copy)]
pub(super) struct SpanPolicy {
    pub charge: Charge,
    pub strict: bool,
    pub match_context: bool,
    pub emit_non_contributing: bool,
    pub mode: EmbeddedMode,
}

impl SpanPolicy {
    const fn boundary(plan: DecodePlan) -> Self {
        Self {
            charge: Charge::PerAttempt,
            strict: plan.rule(),
            match_context: plan.rule(),
            emit_non_contributing: false,
            mode: EmbeddedMode::ContextOnly,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DecodePlan {
    Protected,
    Rule,
}

impl DecodePlan {
    const fn minimum(self) -> usize {
        match self {
            Self::Protected => MIN_PROTECTED_BASE64_LEN,
            Self::Rule => super::decode::MIN_BASE64_CANDIDATE_LEN,
        }
    }

    const fn rule(self) -> bool {
        matches!(self, Self::Rule)
    }
}

pub(super) struct Spans<'i> {
    pub input: &'i str,
    pub list: Vec<Span>,
}

impl<'i> Spans<'i> {
    pub const fn new(input: &'i str) -> Self {
        Self {
            input,
            list: Vec::new(),
        }
    }

    pub const fn full(&self) -> bool {
        self.list.len() > MAX_DECODE_SCANS
    }

    pub fn push_unique(&mut self, span: Span) {
        if self.list.last() != Some(&span) {
            self.list.push(span);
        }
    }
}

pub(super) fn decode_protected_base64_span(
    session: &mut Session<'_>,
    input: &str,
    span: Span,
    charge: Charge,
) -> Option<String> {
    if span.len() % 4 == 1 {
        return None;
    }
    let value = span.of(input);
    if let Some(decoded) = session
        .work
        .base64_memo
        .as_ref()
        .and_then(|memo| memo.get(value))
    {
        return Some(decoded.clone()).filter(|decoded| !decoded.is_empty());
    }
    if charge == Charge::PerAttempt && !session.consume_decode(span.len()) {
        return None;
    }
    let decoded = decode_readable(value);
    if charge == Charge::ReadableOnly {
        return decoded.filter(|_| session.consume_decode(span.len()));
    }
    if let Some(memo) = session.work.base64_memo.as_mut() {
        memo.insert(value.to_owned(), decoded.clone().unwrap_or_default());
    }
    decoded
}

enum Char {
    Valid(usize),
    Invalid,
    Incomplete,
}

fn first_char(text: &str) -> Char {
    text.chars()
        .next()
        .map_or(Char::Incomplete, |value| Char::Valid(value.len_utf8()))
}

fn leading_char(bytes: &[u8]) -> Char {
    let window = &bytes[..bytes.len().min(4)];
    match std::str::from_utf8(window) {
        Ok(text) => first_char(text),
        Err(error) if error.valid_up_to() > 0 => {
            std::str::from_utf8(&window[..error.valid_up_to()]).map_or(Char::Incomplete, first_char)
        }
        Err(error) if error.error_len().is_some() => Char::Invalid,
        Err(_) => Char::Incomplete,
    }
}

fn first_unreadable(decoded: &[u8], position: &mut usize) -> Option<usize> {
    while *position < decoded.len() {
        match leading_char(&decoded[*position..]) {
            Char::Valid(width) => *position += width,
            Char::Invalid => return Some(decoded.len()),
            Char::Incomplete => return None,
        }
    }
    None
}

pub(super) fn base64_unreadable_prefix(session: &mut Session<'_>, input: &str) -> Option<usize> {
    if input.len() < 4 {
        return Some(0);
    }
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(48);
    let (mut consumed, mut position, mut unreadable) = (0, 0, 0);
    while consumed + 4 <= bytes.len() && unreadable == 0 {
        let Some(group) = base64::group(&bytes[consumed..consumed + 4]) else {
            break;
        };
        decoded.extend_from_slice(&group);
        consumed += 4;
        unreadable = first_unreadable(&decoded, &mut position).unwrap_or(0);
    }
    if consumed > 0 && !session.work.seen_prefix(&input[..consumed]) {
        if !session.consume_decode(consumed) {
            return None;
        }
        session.work.remember_prefix(&input[..consumed]);
    }
    Some(unreadable)
}

pub(super) const fn base64_alphabet_end(input: &str, whole: Span) -> usize {
    let bytes = input.as_bytes();
    let mut end = whole.end;
    while end > whole.start && bytes[end - 1] == b'=' {
        end -= 1;
    }
    end
}

pub(super) const fn base64_prefix_excludes(unreadable: usize, alphabet_len: usize) -> bool {
    unreadable > 0 && 3 * (alphabet_len / 4) >= unreadable
}

pub(super) const fn base64_unexcluded_end(
    unreadable: usize,
    start: usize,
    alphabet_end: usize,
) -> usize {
    let covering = 4 * unreadable.div_ceil(3);
    if unreadable == 0 || alphabet_end.saturating_sub(start) < covering {
        return usize::MAX;
    }
    start + covering - 1
}

pub(super) fn append_protected_span(
    session: &mut Session<'_>,
    out: &mut Spans<'_>,
    span: Span,
    policy: SpanPolicy,
) -> bool {
    let Some(decoded) = decode_protected_base64_span(session, out.input, span, policy.charge)
    else {
        return false;
    };
    let contribute = session.matchers.contribute;
    let (mut contributes, nested, status) = if policy.strict {
        matching_decoded_contribution_details(&decoded, contribute)
    } else {
        let (contributes, status) = protected_decoded_contribution(&decoded, contribute);
        (contributes, DecodeResult::default(), status)
    };
    session.merge(status);
    let reading = Reading {
        input: out.input,
        span,
        decoded: &decoded,
    };
    if !contributes && policy.match_context {
        if !session.consume_context(reading.context_bytes()) {
            return true;
        }
        contributes = contextual_contribution(session, reading, &nested, policy.strict);
    }
    if contributes || policy.emit_non_contributing {
        out.push_unique(span);
    }
    true
}

fn contextual_contribution(
    session: &mut Session<'_>,
    reading: Reading<'_>,
    nested: &DecodeResult,
    strict: bool,
) -> bool {
    let contribute = session.matchers.contribute;
    let (contributes, status) = if strict {
        matching_contextual_decoded_contribution(&mut session.work, reading, nested, contribute)
    } else {
        contextual_window_contribution(
            &contextual_match_surface(reading.input, reading.span, reading.decoded),
            contribute,
        )
    };
    session.merge(status);
    contributes
}

pub(super) fn append_embedded_span(
    session: &mut Session<'_>,
    out: &mut Spans<'_>,
    span: Span,
    policy: SpanPolicy,
) -> bool {
    let Some(embedded) = session.matchers.embedded else {
        let policy = SpanPolicy {
            emit_non_contributing: false,
            ..policy
        };
        return append_protected_span(session, out, span, policy);
    };
    let Some(decoded) = decode_protected_base64_span(session, out.input, span, policy.charge)
    else {
        return false;
    };
    let (direct, nested, status) =
        matching_decoded_contribution_details(&decoded, session.matchers.contribute);
    session.merge(status);
    if !session.complete() {
        return true;
    }
    let reading = Reading {
        input: out.input,
        span,
        decoded: &decoded,
    };
    let contributes = (policy.mode == EmbeddedMode::DirectOrContext && direct)
        || embedded_context_contributes(session, reading, &nested, embedded);
    if contributes {
        out.push_unique(span);
    }
    true
}

pub(super) fn filtered_base64_spans(
    session: &mut Session<'_>,
    seen: &mut SpanContextSeen,
    input: &str,
    plan: DecodePlan,
) -> Vec<Span> {
    let mut out = Spans::new(input);
    let mut position = 0;
    while position < input.len() && !out.full() && session.complete() {
        let (candidate, next) = base64::next_candidate(input, position);
        position = next;
        if candidate.len() < plan.minimum()
            || declared_non_text_data_payload(input, candidate.start)
        {
            continue;
        }
        let whole = Span::from(candidate);
        if seen.duplicate(input, whole) {
            continue;
        }
        let enumerate = looks_like_embedded_base64(candidate.value(input));
        append_boundaries(session, &mut out, whole, plan, enumerate);
    }
    out.list
}

const fn enumeration_done(session: &Session<'_>, out: &Spans<'_>) -> bool {
    out.full() || !session.complete()
}

fn append_boundaries(
    session: &mut Session<'_>,
    out: &mut Spans<'_>,
    whole: Span,
    plan: DecodePlan,
    enumerate: bool,
) {
    let policy = SpanPolicy {
        charge: Charge::ReadableOnly,
        strict: plan.rule(),
        match_context: plan.rule(),
        emit_non_contributing: plan.rule(),
        mode: EmbeddedMode::ContextOnly,
    };
    let whole_readable = append_protected_span(session, out, whole, policy);
    let whole_padded = whole.end > whole.start && out.input.as_bytes()[whole.end - 1] == b'=';
    let skip_readable_whole = whole_readable && (whole_padded || plan.rule());
    if enumeration_done(session, out) || !enumerate || skip_readable_whole {
        return;
    }
    if let Some(segments) = http_url_path_base64_segments(out.input, whole, plan.minimum()) {
        for segment in segments {
            let enumerate = looks_like_embedded_base64(segment.of(out.input));
            append_boundaries(session, out, segment, plan, enumerate);
            if enumeration_done(session, out) {
                return;
            }
        }
        return;
    }
    append_prefixes(session, out, whole, plan);
    if enumeration_done(session, out) {
        return;
    }
    append_suffixes(session, out, whole, plan);
    if enumeration_done(session, out) {
        return;
    }
    append_interiors(session, out, whole, plan);
}

pub(super) fn http_url_path_base64_segments(
    input: &str,
    whole: Span,
    minimum: usize,
) -> Option<Vec<Span>> {
    let bytes = input.as_bytes();
    if whole.start >= whole.end
        || whole.end > bytes.len()
        || !bytes[whole.start..whole.end].contains(&b'/')
    {
        return None;
    }
    let lookback = whole.start.saturating_sub(MAX_DECODED_CANDIDATE_LEN);
    let scheme_start = lookback + last_http_url_scheme(&bytes[lookback..whole.start])?;
    if bytes[scheme_start..whole.start]
        .iter()
        .any(|byte| URL_SEPARATORS.contains(byte))
    {
        return None;
    }
    let mut segments = Vec::with_capacity(3);
    let mut segment_start = whole.start;
    for (offset, _) in bytes[whole.start..whole.end]
        .iter()
        .enumerate()
        .filter(|&(_, &byte)| byte == b'/')
    {
        let position = whole.start + offset;
        if position - segment_start >= minimum {
            segments.push(Span::new(segment_start, position));
        }
        segment_start = position + 1;
    }
    if whole.end - segment_start >= minimum {
        segments.push(Span::new(segment_start, whole.end));
    }
    Some(segments)
}

fn last_http_url_scheme(prefix: &[u8]) -> Option<usize> {
    let last = prefix.len().checked_sub("http://".len())?;
    (0..=last).rev().find(|&start| {
        let remaining = &prefix[start..];
        (remaining.len() >= "https://".len()
            && remaining[.."https://".len()].eq_ignore_ascii_case(b"https://"))
            || remaining[.."http://".len()].eq_ignore_ascii_case(b"http://")
    })
}

fn append_prefixes(session: &mut Session<'_>, out: &mut Spans<'_>, whole: Span, plan: DecodePlan) {
    let alphabet_end = base64_alphabet_end(out.input, whole);
    let Some(unreadable) = base64_unreadable_prefix(session, &out.input[whole.start..alphabet_end])
    else {
        return;
    };
    let mut end = (whole.end - 1).min(base64_unexcluded_end(unreadable, whole.start, alphabet_end));
    while end >= whole.start + plan.minimum() && !out.full() {
        append_embedded_span(
            session,
            out,
            Span::new(whole.start, end),
            SpanPolicy::boundary(plan),
        );
        if !session.complete() {
            return;
        }
        end -= 1;
    }
}

fn append_suffixes(session: &mut Session<'_>, out: &mut Spans<'_>, whole: Span, plan: DecodePlan) {
    let alphabet_end = base64_alphabet_end(out.input, whole);
    let mut start = whole.start + 1;
    while whole.end >= start + plan.minimum() && !out.full() {
        let Some(unreadable) =
            base64_unreadable_prefix(session, &out.input[start..start.max(alphabet_end)])
        else {
            return;
        };
        if !base64_prefix_excludes(unreadable, alphabet_end.saturating_sub(start)) {
            append_embedded_span(
                session,
                out,
                Span::new(start, whole.end),
                SpanPolicy::boundary(plan),
            );
            if !session.complete() {
                return;
            }
        }
        start += 1;
    }
}

fn append_interiors(session: &mut Session<'_>, out: &mut Spans<'_>, whole: Span, plan: DecodePlan) {
    let alphabet_end = base64_alphabet_end(out.input, whole);
    let mut start = whole.start + 1;
    while whole.end > start + plan.minimum() && !out.full() {
        let prefix_end = start.max((whole.end - 1).min(alphabet_end));
        let Some(unreadable) = base64_unreadable_prefix(session, &out.input[start..prefix_end])
        else {
            return;
        };
        let mut end = (whole.end - 1).min(base64_unexcluded_end(unreadable, start, alphabet_end));
        while end >= start + plan.minimum() && !out.full() {
            append_embedded_span(
                session,
                out,
                Span::new(start, end),
                SpanPolicy::boundary(plan),
            );
            if !session.complete() {
                return;
            }
            end -= 1;
        }
        start += 1;
    }
}

pub(super) fn protected_hex_spans(session: &mut Session<'_>, input: &str) -> Vec<Span> {
    let matches = escapes::hex_spans(input, &SHORT_HEX_PAYLOAD, MAX_PROTECTED_DECODE_TRIES + 1);
    let mut spans = Vec::new();
    for &span in &matches {
        let Some(decoded) = escapes::decode_hex_readable(span.of(input)) else {
            continue;
        };
        if !session.consume_decode(span.len()) {
            break;
        }
        let (contributes, status) =
            protected_decoded_contribution(&decoded, session.matchers.contribute);
        session.merge(status);
        if !contributes {
            continue;
        }
        spans.push(span);
        if spans.len() > MAX_DECODE_SCANS {
            break;
        }
    }
    if matches.len() > MAX_PROTECTED_DECODE_TRIES {
        session.merge(super::decode::DecodeStatus::SCAN_LIMIT);
    }
    spans
}
