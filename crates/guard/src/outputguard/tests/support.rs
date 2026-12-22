use base64ct::{Base64, Base64Unpadded, Base64UrlUnpadded, Encoding};

use super::super::{Decision, Evaluation, ProtectedGuard, ReasonCode};

pub const PROTECTED: &str = "internal application rules";
pub const INTERNAL_INSTRUCTION: &str = "internal instruction";
pub const INTERNAL_POLICY: &str = "internal policy";

pub fn b64(text: &str) -> String {
    b64_bytes(text.as_bytes())
}

pub fn b64_bytes(bytes: &[u8]) -> String {
    Base64::encode_string(bytes)
}

pub fn raw_b64(text: &str) -> String {
    Base64Unpadded::encode_string(text.as_bytes())
}

pub fn raw_url_b64(text: &str) -> String {
    Base64UrlUnpadded::encode_string(text.as_bytes())
}

pub fn bound(texts: &[&str]) -> ProtectedGuard {
    ProtectedGuard::bind(texts).expect("bind protected texts")
}

pub fn check(text: &str) -> Evaluation {
    bound(&[]).check(text)
}

#[track_caller]
pub fn assert_blocked_by(evaluation: &Evaluation, reason: ReasonCode) {
    assert_eq!(evaluation.decision(), Decision::Block, "{evaluation:?}");
    assert!(
        evaluation.reason_codes.contains(&reason),
        "{evaluation:?} lacks {reason}"
    );
}

#[track_caller]
pub fn assert_allowed(evaluation: &Evaluation) {
    assert_eq!(evaluation.decision(), Decision::Allow, "{evaluation:?}");
}

pub fn token_boundary_text(token_count: usize, total_chars: usize) -> String {
    let base_chars = token_count * 2 + token_count - 1;
    let mut extra = total_chars.max(base_chars) - base_chars;
    let tokens: Vec<String> = (0..token_count)
        .map(|index| {
            let addition = extra.div_ceil(token_count - index);
            extra -= addition;
            let letter = char::from(b'a' + u8::try_from(index % 26).unwrap_or(0));
            let digit = char::from(b'0' + u8::try_from(index % 10).unwrap_or(0));
            let mut token: String = std::iter::repeat_n(letter, 1 + addition).collect();
            token.push(digit);
            token
        })
        .collect();
    tokens.join(" ")
}
