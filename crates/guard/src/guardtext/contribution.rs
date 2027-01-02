use super::admission::contextual_admission_candidate;
use super::base64::{self, decode_readable};
use super::decode::{self, DecodeResult, DecodeStatus, MAX_DECODE_DEPTH};
use super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::rules::fast_path::decode_single_short_rule_context;
use super::scan::{Span, replace_span};
use super::surface::{
    MIN_SHORT_BASE64_LEN, has_plausible_short_decode_surface, looks_like_embedded_base64,
};
use super::work::{Contribute, EmbeddedMatcher, Session, Work};

#[derive(Clone, Copy)]
pub(super) struct Reading<'a> {
    pub input: &'a str,
    pub span: Span,
    pub decoded: &'a str,
}

impl Reading<'_> {
    pub const fn context_bytes(self) -> usize {
        self.input.len() - self.span.len() + self.decoded.len()
    }

    pub fn surface(self) -> String {
        contextual_match_surface(self.input, self.span, self.decoded)
    }
}

pub(super) fn contextual_match_surface(input: &str, span: Span, decoded: &str) -> String {
    contextual_admission_candidate(input, span, decoded)
        .unwrap_or_else(|| replace_span(input, span, decoded))
}

pub(super) fn protected_decoded_contribution(
    decoded: &str,
    matcher: Contribute<'_>,
) -> (bool, DecodeStatus) {
    decoded_contribution(decoded, matcher, true)
}

pub(super) fn contextual_window_contribution(
    window: &str,
    matcher: Contribute<'_>,
) -> (bool, DecodeStatus) {
    decoded_contribution(window, matcher, false)
}

fn decoded_contribution(
    decoded: &str,
    matcher: Contribute<'_>,
    retain_potential: bool,
) -> (bool, DecodeStatus) {
    if matcher(decoded) {
        return (true, DecodeStatus::default());
    }
    let nested = decode::decode_candidates(decoded);
    if !nested.is_complete() {
        return (false, nested.status);
    }
    let contributes = nested.candidates.iter().any(|candidate| matcher(candidate))
        || short_nested_decode_may_contribute(decoded, matcher)
        || (retain_potential && has_plausible_short_decode_surface(decoded));
    (contributes, DecodeStatus::default())
}

pub(super) fn matching_decoded_contribution_details(
    decoded: &str,
    matcher: Contribute<'_>,
) -> (bool, DecodeResult, DecodeStatus) {
    if matcher(decoded) {
        return (true, DecodeResult::default(), DecodeStatus::default());
    }
    let nested = decode::decode_candidates(decoded);
    if !nested.is_complete() {
        let status = nested.status;
        return (false, nested, status);
    }
    if nested.candidates.iter().any(|candidate| matcher(candidate)) {
        return (true, nested, DecodeStatus::default());
    }
    if nested.max_depth >= MAX_DECODE_DEPTH {
        return (false, nested, DecodeStatus::DEPTH_LIMIT);
    }
    if short_nested_decode_may_contribute(decoded, matcher) {
        return (true, nested, DecodeStatus::default());
    }
    match decode_single_short_rule_context(decoded, matcher) {
        Some(short) if !short.is_complete() => (false, nested, short.status),
        Some(short) if !short.candidates.is_empty() => (true, nested, DecodeStatus::default()),
        _ => (false, nested, DecodeStatus::default()),
    }
}

pub(super) fn matching_contextual_decoded_contribution(
    work: &mut Work,
    reading: Reading<'_>,
    nested: &DecodeResult,
    matcher: Contribute<'_>,
) -> (bool, DecodeStatus) {
    let mut status = DecodeStatus::default();
    if matcher(&reading.surface()) {
        return (true, status);
    }
    for candidate in &nested.candidates {
        let surface = contextual_match_surface(reading.input, reading.span, candidate);
        if !work.consume_context(&mut status, surface.len()) {
            return (false, status);
        }
        if matcher(&surface) {
            return (true, status);
        }
    }
    (false, status)
}

fn short_nested_decode_may_contribute(input: &str, matcher: Contribute<'_>) -> bool {
    let base64_contributes = base64::candidates(input)
        .filter(|candidate| {
            candidate.len() >= MIN_SHORT_BASE64_LEN
                && looks_like_embedded_base64(candidate.value(input))
        })
        .filter_map(|candidate| decode_readable(candidate.value(input)))
        .any(|decoded| matcher(&decoded));
    base64_contributes
        || escapes::standard_hex_spans(input, &SHORT_HEX_PAYLOAD)
            .into_iter()
            .filter_map(|span| escapes::decode_hex_readable(span.of(input)))
            .any(|decoded| matcher(&decoded))
}

pub(super) fn embedded_context_contributes(
    session: &mut Session<'_>,
    reading: Reading<'_>,
    nested: &DecodeResult,
    matcher: EmbeddedMatcher<'_>,
) -> bool {
    embedded_context_matches(session, reading, matcher)
        || nested.candidates.iter().any(|candidate| {
            let nested_reading = Reading {
                decoded: candidate,
                ..reading
            };
            embedded_context_matches(session, nested_reading, matcher)
        })
}

fn embedded_context_matches(
    session: &mut Session<'_>,
    reading: Reading<'_>,
    matcher: EmbeddedMatcher<'_>,
) -> bool {
    let radius = session.work.embedded_radius;
    if radius > 0 {
        let window = reading.span.start.min(radius)
            + reading.decoded.len()
            + (reading.input.len() - reading.span.end).min(radius);
        if !session.consume_context(window) {
            return false;
        }
    }
    matcher(
        reading.input,
        reading.span.start,
        reading.span.end,
        reading.decoded,
    )
}
