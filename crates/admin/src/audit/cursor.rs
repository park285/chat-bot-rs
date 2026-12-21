use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid admin audit cursor")]
pub struct InvalidCursor;

pub fn encode_cursor(offset: usize) -> String {
    offset.to_string()
}

pub fn decode_cursor(raw: &str) -> Result<usize, InvalidCursor> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(0);
    }
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InvalidCursor);
    }
    raw.parse::<i64>()
        .ok()
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or(InvalidCursor)
}
