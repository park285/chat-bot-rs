use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const MIN_RFC3339_LEN: usize = 20;

fn is_strict_rfc3339(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= MIN_RFC3339_LEN
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && &bytes[17..19] != b"60"
        && !bytes.ends_with(b"z")
}

pub fn parse(text: &str) -> Option<OffsetDateTime> {
    if !is_strict_rfc3339(text) {
        return None;
    }
    OffsetDateTime::parse(text, &Rfc3339).ok()
}
