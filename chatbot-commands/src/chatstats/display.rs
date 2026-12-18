use chatbot_platform::plaintext::{display_name, strip_bidi_controls};

pub fn display_or(value: &str, placeholder: &str) -> String {
    match display_name(value) {
        visible if visible.is_empty() => placeholder.to_owned(),
        visible => visible,
    }
}

pub fn summary_text(value: &str) -> String {
    let stripped = strip_bidi_controls(value);
    let mut text = String::with_capacity(stripped.len());
    let mut letters = stripped.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '\r' => {
                letters.next_if_eq(&'\n');
                text.push('\n');
            }
            '\n' | '\t' => text.push(letter),
            '\u{2028}' | '\u{2029}' => text.push('\n'),
            letter if letter.is_control() => {}
            letter => text.push(letter),
        }
    }
    text.trim().to_owned()
}

pub fn without_queries(text: &str) -> String {
    let mut redacted = String::with_capacity(text.len());
    for piece in text.split_inclusive(char::is_whitespace) {
        let token = piece.trim_end_matches(char::is_whitespace);
        let gap = &piece[token.len()..];
        match token.find('?') {
            Some(query) if token[..query].contains('/') => redacted.push_str(&token[..query]),
            _ => redacted.push_str(token),
        }
        redacted.push_str(gap);
    }
    redacted
}
