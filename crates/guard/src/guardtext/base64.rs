use std::borrow::Cow;

use base64ct::{Base64, Base64Unpadded, Base64Url, Base64UrlUnpadded, Encoding};

use super::unicode17;

const PADDING: u8 = b'=';

const fn is_line_break(byte: u8) -> bool {
    matches!(byte, b'\n' | b'\r')
}

fn decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let padded = bytes.contains(&PADDING);
    let url = bytes.iter().any(|&byte| matches!(byte, b'-' | b'_'))
        && !bytes.iter().any(|&byte| matches!(byte, b'+' | b'/'));
    let text: Cow<'_, str> = if bytes.iter().copied().any(is_line_break) {
        Cow::Owned(
            input
                .chars()
                .filter(|&value| value != '\n' && value != '\r')
                .collect(),
        )
    } else {
        Cow::Borrowed(input)
    };
    match (padded, url) {
        (true, true) => Base64Url::decode_vec(&text),
        (true, false) => Base64::decode_vec(&text),
        (false, true) => Base64UrlUnpadded::decode_vec(&text),
        (false, false) => Base64Unpadded::decode_vec(&text),
    }
    .ok()
}

fn base64_reading(input: &str, decoded: Vec<u8>) -> Option<Vec<u8>> {
    if input.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if !input.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Some(decoded);
    }
    String::from_utf8_lossy(&decoded)
        .chars()
        .any(|value| unicode17::is_letter(value) || unicode17::is_number(value))
        .then_some(decoded)
}

pub fn decode_base64_candidate(input: &str) -> Option<Vec<u8>> {
    if input.is_empty() {
        return None;
    }
    decode(input).and_then(|decoded| base64_reading(input, decoded))
}

pub(super) fn decode_readable(input: &str) -> Option<String> {
    decode_base64_candidate(input).and_then(readable_text)
}

pub(super) fn readable_text(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes)
        .ok()
        .filter(|text| is_readable_str(text))
}

pub(super) fn is_readable_bytes(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(is_readable_str)
}

pub(super) fn is_readable_str(text: &str) -> bool {
    let mut total = 0usize;
    let mut printable = 0usize;
    for value in text.chars() {
        total += 1;
        if unicode17::is_print(value) || unicode17::is_space(value) {
            printable += 1;
        }
    }
    total > 0 && printable * 100 > total * 90
}

const ALPHABET: [bool; 256] = {
    let mut alphabet = [false; 256];
    let mut byte = 0u8;
    while byte < 128 {
        alphabet[byte as usize] =
            byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_');
        byte += 1;
    }
    alphabet
};

pub(super) const fn is_base64_char(byte: u8) -> bool {
    ALPHABET[byte as usize]
}

pub(super) const fn is_encoded_value_byte(byte: u8) -> bool {
    is_base64_char(byte) || byte == PADDING
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Candidate {
    pub start: usize,
    pub end: usize,
}

impl Candidate {
    pub const fn len(self) -> usize {
        self.end - self.start
    }

    pub fn value(self, input: &str) -> &str {
        if self.start == self.end {
            return "";
        }
        &input[self.start..self.end]
    }
}

pub(super) const fn next_candidate(input: &str, start: usize) -> (Candidate, usize) {
    let bytes = input.as_bytes();
    if !is_base64_char(bytes[start]) {
        return (Candidate { start, end: start }, start + 1);
    }
    let end = token_end(bytes, start);
    (Candidate { start, end }, end)
}

pub(super) const fn token_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && is_base64_char(bytes[end]) {
        end += 1;
    }
    let mut padding = 0;
    while end < bytes.len() && bytes[end] == PADDING && padding < 2 {
        end += 1;
        padding += 1;
    }
    end
}

pub(super) fn candidates(input: &str) -> impl Iterator<Item = Candidate> + '_ {
    let mut position = 0;
    std::iter::from_fn(move || {
        if position >= input.len() {
            return None;
        }
        let (candidate, next) = next_candidate(input, position);
        position = next;
        Some(candidate)
    })
}

fn digit(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

pub(super) fn group(bytes: &[u8]) -> Option<[u8; 3]> {
    let mut value = 0u32;
    for &byte in bytes {
        value = value << 6 | digit(byte)?;
    }
    let [_, first, second, third] = value.to_be_bytes();
    Some([first, second, third])
}
