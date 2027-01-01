use super::base64::{self, decode_readable};
use super::decode;
use super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::scan::Span;

const DIGEST_HEX_THRESHOLD: usize = 32;
pub(super) const MAX_SHORT_BASE64_CANDIDATE_LEN: usize = decode::MIN_BASE64_CANDIDATE_LEN - 1;
pub(super) const MIN_SHORT_BASE64_LEN: usize = 4;
pub(super) const MAX_SHORT_HEX_BYTES: usize = 4;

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

pub(super) fn has_decodable_short_rule_decode_surface(input: &str) -> bool {
    if escapes::contains_hex_fold(input)
        && short_rule_hex_spans(input)
            .iter()
            .any(|span| span.end > span.start)
    {
        return true;
    }
    base64::candidates(input)
        .filter(|candidate| candidate.len() >= MIN_SHORT_BASE64_LEN)
        .any(|candidate| {
            let value = candidate.value(input);
            if value.len() > MAX_SHORT_BASE64_CANDIDATE_LEN {
                looks_like_embedded_base64(value)
            } else {
                decode_readable(value).is_some()
            }
        })
}

pub(super) fn plausible_short_base64_value(value: &str) -> bool {
    looks_like_embedded_base64(value) || decode_readable(value).is_some()
}

pub(super) fn decoded_hex_byte_count(payload: &str) -> usize {
    payload
        .bytes()
        .filter(|&byte| escapes::is_hex(byte))
        .count()
        / 2
}

pub(super) fn short_rule_hex_spans(input: &str) -> Vec<Span> {
    escapes::standard_hex_spans(input, &SHORT_HEX_PAYLOAD)
        .into_iter()
        .filter(|span| decoded_hex_byte_count(span.of(input)) < MAX_SHORT_HEX_BYTES)
        .collect()
}

pub(super) fn has_plausible_short_rule_decode_surface(input: &str) -> bool {
    if escapes::contains_hex_fold(input)
        && short_rule_hex_spans(input)
            .iter()
            .any(|span| span.end > span.start)
    {
        return true;
    }
    base64::candidates(input)
        .filter(|candidate| candidate.len() >= MIN_SHORT_BASE64_LEN)
        .any(|candidate| {
            let value = candidate.value(input);
            if value.len() <= MAX_SHORT_BASE64_CANDIDATE_LEN {
                plausible_short_base64_value(value)
            } else {
                looks_like_embedded_base64(value)
            }
        })
}
