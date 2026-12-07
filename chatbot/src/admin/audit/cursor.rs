use base64ct::{Base64UrlUnpadded, Encoding};
use thiserror::Error;

const PREFIX: &[u8] = b"offset:";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid admin audit cursor")]
pub struct InvalidCursor;

pub fn encode_cursor(offset: usize) -> String {
    Base64UrlUnpadded::encode_string(format!("offset:{offset}").as_bytes())
}

pub fn decode_cursor(raw: &str) -> Result<usize, InvalidCursor> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(0);
    }
    let decoded = decode(raw).ok_or(InvalidCursor)?;
    let digits = decoded
        .strip_prefix(PREFIX)
        .filter(|digits| !digits.is_empty())
        .ok_or(InvalidCursor)?;
    std::str::from_utf8(digits)
        .ok()
        .and_then(|digits| digits.parse::<i64>().ok())
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or(InvalidCursor)
}

fn decode(raw: &str) -> Option<Vec<u8>> {
    let mut symbols: Vec<u8> = raw
        .bytes()
        .filter(|byte| !matches!(byte, b'\r' | b'\n'))
        .collect();
    let unused_bits = match symbols.len() % 4 {
        2 => 4,
        3 => 2,
        _ => 0,
    };
    if let Some(last) = symbols.last_mut() {
        let value = ALPHABET.iter().position(|symbol| symbol == last)?;
        *last = ALPHABET[(value >> unused_bits) << unused_bits];
    }
    Base64UrlUnpadded::decode_vec(std::str::from_utf8(&symbols).ok()?).ok()
}
