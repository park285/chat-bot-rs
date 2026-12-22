pub fn strip_bidi_controls(value: &str) -> String {
    value.chars().filter(|&ch| !is_bidi_control(ch)).collect()
}

pub const fn is_bidi_control(ch: char) -> bool {
    matches!(ch, '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}
