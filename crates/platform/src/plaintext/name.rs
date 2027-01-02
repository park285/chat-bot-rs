use super::bidi::strip_bidi_controls;

pub const MAX_DISPLAY_NAME_CHARS: usize = 80;
pub const MAX_DISPLAY_NAME_SCAN_BYTES: usize = 4096;
const ELLIPSIS: char = '\u{2026}';

pub fn display_name(value: &str) -> String {
    let scanned = &value[..value.floor_char_boundary(MAX_DISPLAY_NAME_SCAN_BYTES)];
    let visible = single_spaced(&strip_bidi_controls(scanned));
    if visible
        .chars()
        .all(|letter| letter == ' ' || is_invisible(letter))
    {
        return String::new();
    }
    match visible.char_indices().nth(MAX_DISPLAY_NAME_CHARS) {
        None if scanned.len() == value.len() => visible,
        _ => {
            let keep = visible
                .char_indices()
                .nth(MAX_DISPLAY_NAME_CHARS - 1)
                .map_or(visible.len(), |(index, _)| index);
            let mut shortened = visible[..keep].trim_end().to_owned();
            shortened.push(ELLIPSIS);
            shortened
        }
    }
}

const fn is_invisible(letter: char) -> bool {
    matches!(
        letter,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'
            | '\u{1160}'
            | '\u{17b4}'
            | '\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn single_spaced(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    for word in text.split(|letter: char| letter.is_control() || letter.is_whitespace()) {
        if word.is_empty() {
            continue;
        }
        if !spaced.is_empty() {
            spaced.push(' ');
        }
        spaced.push_str(word);
    }
    spaced
}
