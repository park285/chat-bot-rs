use zeroize::Zeroizing;

#[derive(Debug, Default)]
pub(super) struct Query(Vec<(&'static str, String)>);

impl Query {
    pub(super) fn with(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.0.push((key, value.into()));
        self
    }

    pub(super) fn with_optional(self, key: &'static str, value: Option<impl Into<String>>) -> Self {
        match value {
            Some(value) => self.with(key, value),
            None => self,
        }
    }

    pub(super) fn encode(mut self) -> String {
        self.0.sort_by_key(|(key, _)| *key);
        let mut encoded = String::new();
        write_pairs(
            &mut encoded,
            self.0.iter().map(|(key, value)| (*key, value.as_str())),
        );
        encoded
    }
}

pub(super) fn encode_secret(pairs: &mut [(&str, &str)]) -> Zeroizing<String> {
    pairs.sort_by_key(|(key, _)| *key);
    let capacity = pairs
        .iter()
        .map(|(key, value)| escaped_len(key) + 1 + escaped_len(value))
        .sum::<usize>()
        + pairs.len().saturating_sub(1);
    let mut encoded = Zeroizing::new(String::with_capacity(capacity));
    write_pairs(&mut encoded, pairs.iter().copied());
    encoded
}

fn escaped_len(text: &str) -> usize {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b' ' => 1,
            _ => 3,
        })
        .sum()
}

fn write_pairs<'a>(encoded: &mut String, pairs: impl Iterator<Item = (&'a str, &'a str)>) {
    for (index, (key, value)) in pairs.enumerate() {
        if index > 0 {
            encoded.push('&');
        }
        escape_into(encoded, key);
        encoded.push('=');
        escape_into(encoded, value);
    }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn escape_into(encoded: &mut String, text: &str) {
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            b' ' => encoded.push('+'),
            _ => {
                encoded.push('%');
                encoded.push(char::from(HEX[usize::from(byte >> 4)]));
                encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
            }
        }
    }
}
