use super::admission::contextual_admission_candidate;
use super::base64::{self, decode_readable};
use super::decode::{self, DecodeResult, DecodeStatus, MAX_DECODE_DEPTH, Span, replace_span};
use super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::rules;
use super::work::{Contribute, EmbeddedMatcher, Session, Work};

const MIN_SHORT_BASE64_LEN: usize = 4;
const DIGEST_HEX_THRESHOLD: usize = 32;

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
    contribute: Option<Contribute<'_>>,
) -> (bool, DecodeStatus) {
    decoded_contribution(decoded, contribute, true)
}

pub(super) fn contextual_window_contribution(
    window: &str,
    contribute: Option<Contribute<'_>>,
) -> (bool, DecodeStatus) {
    decoded_contribution(window, contribute, false)
}

fn decoded_contribution(
    decoded: &str,
    contribute: Option<Contribute<'_>>,
    retain_potential: bool,
) -> (bool, DecodeStatus) {
    let Some(matcher) = contribute else {
        return (true, DecodeStatus::default());
    };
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
    contribute: Option<Contribute<'_>>,
) -> (bool, DecodeResult, DecodeStatus) {
    let Some(matcher) = contribute else {
        return (true, DecodeResult::default(), DecodeStatus::default());
    };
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
    match rules::decode_single_short_rule_context(decoded, matcher) {
        Some(short) if !short.is_complete() => (false, nested, short.status),
        Some(short) if !short.candidates.is_empty() => (true, nested, DecodeStatus::default()),
        _ => (false, nested, DecodeStatus::default()),
    }
}

pub(super) fn matching_contextual_decoded_contribution(
    work: &mut Work,
    reading: Reading<'_>,
    nested: &DecodeResult,
    contribute: Option<Contribute<'_>>,
) -> (bool, DecodeStatus) {
    let mut status = DecodeStatus::default();
    let Some(matcher) = contribute else {
        return (true, status);
    };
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

pub(super) fn has_plausible_short_decode_surface(input: &str) -> bool {
    if SHORT_HEX_PAYLOAD.is_match(input) {
        return true;
    }
    base64::candidates(input)
        .filter(|candidate| candidate.len() >= MIN_SHORT_BASE64_LEN)
        .any(|candidate| {
            let value = candidate.value(input);
            looks_like_embedded_base64(value) || decode_readable(value).is_some()
        })
}

pub(super) fn looks_like_embedded_base64(value: &str) -> bool {
    if value.ends_with('=') {
        return true;
    }
    if value.len() >= DIGEST_HEX_THRESHOLD
        && (escapes::all_hex(value.as_bytes()) || looks_like_decorated_hex_digest(value))
    {
        return false;
    }
    let bytes = value.as_bytes();
    let has_lower = bytes.iter().any(u8::is_ascii_lowercase);
    let has_digit = bytes.iter().any(u8::is_ascii_digit);
    let uppercase_after_first = bytes
        .iter()
        .skip(1)
        .filter(|byte| byte.is_ascii_uppercase())
        .count();
    has_lower && (has_digit || uppercase_after_first >= 3)
}

fn looks_like_decorated_hex_digest(value: &str) -> bool {
    let Some((left, right)) = value.split_once('-') else {
        return false;
    };
    if right.contains('-') {
        return false;
    }
    if is_standard_hex_digest(left) && right.eq_ignore_ascii_case("artifact") {
        return true;
    }
    let want_bytes = match left.to_ascii_lowercase().as_str() {
        "md5" => 16,
        "sha1" => 20,
        "sha224" => 28,
        "sha256" => 32,
        "sha384" => 48,
        "sha512" => 64,
        _ => return false,
    };
    right.len() == want_bytes * 2 && escapes::all_hex(right.as_bytes())
}

fn is_standard_hex_digest(value: &str) -> bool {
    matches!(value.len(), 32 | 40 | 56 | 64 | 96 | 128) && escapes::all_hex(value.as_bytes())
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
