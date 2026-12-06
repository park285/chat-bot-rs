use aws_lc_rs::digest::{Context, SHA256, digest};

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const LOG_REF_BYTES: usize = 8;

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, &byte| {
            text.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
            text
        })
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(digest(&SHA256, data).as_ref());
    out
}

pub fn sha256_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    for part in parts {
        let len = u64::try_from(part.len()).unwrap_or(u64::MAX);
        context.update(&len.to_le_bytes());
        context.update(part);
    }
    let mut out = [0; 32];
    out.copy_from_slice(context.finish().as_ref());
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&sha256(data))
}

pub fn log_ref(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    hex(&digest(&SHA256, value.as_bytes()).as_ref()[..LOG_REF_BYTES])
}

#[cfg(test)]
mod tests;
