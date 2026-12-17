#[cfg(test)]
mod tests;

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn query_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(char::from(byte));
            }
            b' ' => escaped.push('+'),
            _ => {
                escaped.push('%');
                escaped.push(char::from(HEX_UPPER[usize::from(byte >> 4)]));
                escaped.push(char::from(HEX_UPPER[usize::from(byte & 0x0f)]));
            }
        }
    }
    escaped
}

pub fn escape_key_part(raw: &str) -> String {
    query_escape(raw.trim())
}
