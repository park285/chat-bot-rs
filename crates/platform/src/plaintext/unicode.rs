use std::sync::LazyLock;

use regex::Regex;

static LETTER: LazyLock<Regex> = LazyLock::new(|| class(r"\p{L}"));
static DECIMAL_DIGIT: LazyLock<Regex> = LazyLock::new(|| class(r"\p{Nd}"));
static HANGUL: LazyLock<Regex> = LazyLock::new(|| class(r"\p{Hangul}"));
static PROSE_LETTER: LazyLock<Regex> = LazyLock::new(|| class(r"[\p{L}&&[^\x00-\x7F]&&\P{Greek}]"));

fn class(pattern: &str) -> Regex {
    Regex::new(pattern).expect("Unicode class pattern compiles")
}

pub(super) fn is_letter(ch: char) -> bool {
    if ch.is_ascii() {
        ch.is_ascii_alphabetic()
    } else {
        LETTER.is_match(ch.encode_utf8(&mut [0; 4]))
    }
}

pub(super) fn is_digit(ch: char) -> bool {
    if ch.is_ascii() {
        ch.is_ascii_digit()
    } else {
        DECIMAL_DIGIT.is_match(ch.encode_utf8(&mut [0; 4]))
    }
}

pub(super) fn contains_hangul(text: &str) -> bool {
    HANGUL.is_match(text)
}

pub(super) fn contains_prose_letter(text: &str) -> bool {
    PROSE_LETTER.is_match(text)
}
