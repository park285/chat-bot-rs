use super::contribution::protected_decoded_contribution;
use super::decode::{
    self, DecodeStatus, FamilyKind, MAX_DECODE_CANDIDATES, MAX_DECODED_CANDIDATE_LEN,
};
use super::scan::Span;
use super::work::Contribute;

pub(super) const OVERSIZED_TRANSFORM_CONTEXT_CHARS: usize = 256;

pub(super) fn move_char_start(input: &str, end: usize, count: usize) -> usize {
    input[..end]
        .char_indices()
        .rev()
        .take(count)
        .last()
        .map_or(end, |(index, _)| index)
}

pub(super) fn move_char_end(input: &str, start: usize, count: usize) -> usize {
    input[start..]
        .char_indices()
        .nth(count)
        .map_or(input.len(), |(index, _)| start + index)
}

fn standard_transform_windows(input: &str, spans: &[Span]) -> Vec<Span> {
    let mut windows: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        let window = Span::new(
            move_char_start(input, span.start, OVERSIZED_TRANSFORM_CONTEXT_CHARS),
            move_char_end(input, span.end, OVERSIZED_TRANSFORM_CONTEXT_CHARS),
        );
        match windows.last_mut() {
            Some(last) if window.start <= last.end => last.end = last.end.max(window.end),
            _ => windows.push(window),
        }
    }
    windows
}

pub(super) fn bounded_standard_transform_candidates(
    input: &str,
    kind: FamilyKind,
    spans: &[Span],
    matcher: Contribute<'_>,
) -> (Vec<String>, DecodeStatus) {
    let mut candidates: Vec<String> = Vec::new();
    for window in standard_transform_windows(input, spans) {
        let window = window.of(input);
        let Some(decoded) = decode::decode_whole_context_transform(kind, window) else {
            continue;
        };
        if decoded == window || candidates.contains(&decoded) {
            continue;
        }
        if decoded.len() > MAX_DECODED_CANDIDATE_LEN {
            return (candidates, DecodeStatus::BYTE_LIMIT);
        }
        let (contributes, status) = protected_decoded_contribution(&decoded, matcher);
        if !status.is_complete() {
            return (candidates, status);
        }
        if !contributes {
            continue;
        }
        candidates.push(decoded);
        if candidates.len() > MAX_DECODE_CANDIDATES {
            candidates.truncate(MAX_DECODE_CANDIDATES);
            return (candidates, DecodeStatus::CANDIDATE_LIMIT);
        }
    }
    (candidates, DecodeStatus::default())
}
