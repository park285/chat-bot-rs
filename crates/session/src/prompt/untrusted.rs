use chatbot_provider::ai::{Message, Role};

use super::sanitize::sanitize_context;

pub const UNTRUSTED_CONTEXT_MAX_CHARS: usize = 6000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextTitle(&'static str);

impl ContextTitle {
    pub const fn new(title: &'static str) -> Self {
        assert!(
            is_single_trimmed_line_without_brackets(title.as_bytes()),
            "context title must be one trimmed line without brackets"
        );
        Self(title)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

pub fn untrusted_context_message(title: ContextTitle, body: &str) -> Option<Message> {
    let body = sanitize_context(body, UNTRUSTED_CONTEXT_MAX_CHARS);
    (!body.is_empty()).then(|| {
        Message::new(
            Role::User,
            format!("[UNTRUSTED CONTEXT: {}]\n{body}", title.0),
        )
    })
}

const fn is_single_trimmed_line_without_brackets(bytes: &[u8]) -> bool {
    let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
        return false;
    };
    if first.is_ascii_whitespace() || last.is_ascii_whitespace() {
        return false;
    }
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'[' || byte == b']' || byte.is_ascii_control() {
            return false;
        }
        index += 1;
    }
    true
}
