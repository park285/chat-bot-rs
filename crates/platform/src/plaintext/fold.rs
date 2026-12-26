pub fn lower(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut lower = String::with_capacity(text.len());
    lower.extend(text.chars().map(|letter| match letter {
        '\u{130}' => 'i',
        letter => letter.to_lowercase().next().unwrap_or(letter),
    }));
    lower
}

pub fn fold_eq_ascii(text: &str, ascii: &str) -> bool {
    let mut characters = text.chars();
    ascii.bytes().all(|byte| {
        characters
            .next()
            .is_some_and(|character| folds_to(character, byte))
    }) && characters.next().is_none()
}

fn folds_to(character: char, byte: u8) -> bool {
    character.eq_ignore_ascii_case(&char::from(byte))
        || matches!(
            (character, byte.to_ascii_lowercase()),
            ('\u{212a}', b'k') | ('\u{17f}', b's')
        )
}

pub fn lossy_string(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().map(|_| '\u{fffd}'));
    }
    text
}
