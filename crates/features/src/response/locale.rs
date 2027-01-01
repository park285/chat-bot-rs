use std::borrow::Cow;

use chatbot_platform::plaintext;

type Ranges = &'static [(u32, u32)];

const HANGUL: Ranges = &[
    (0x1100, 0x11FF),
    (0x302E, 0x302F),
    (0x3131, 0x318E),
    (0x3200, 0x321E),
    (0x3260, 0x327E),
    (0xA960, 0xA97C),
    (0xAC00, 0xD7A3),
    (0xD7B0, 0xD7C6),
    (0xD7CB, 0xD7FB),
    (0xFFA0, 0xFFBE),
    (0xFFC2, 0xFFC7),
    (0xFFCA, 0xFFCF),
    (0xFFD2, 0xFFD7),
    (0xFFDA, 0xFFDC),
];

const KANA: Ranges = &[
    (0x3041, 0x3096),
    (0x309D, 0x309F),
    (0x30A1, 0x30FA),
    (0x30FD, 0x30FF),
    (0x31F0, 0x31FF),
    (0x32D0, 0x32FE),
    (0x3300, 0x3357),
    (0xFF66, 0xFF6F),
    (0xFF71, 0xFF9D),
    (0x1AFF0, 0x1AFF3),
    (0x1AFF5, 0x1AFFB),
    (0x1AFFD, 0x1AFFE),
    (0x1B000, 0x1B122),
    (0x1B132, 0x1B132),
    (0x1B150, 0x1B152),
    (0x1B155, 0x1B155),
    (0x1B164, 0x1B167),
    (0x1F200, 0x1F200),
];

const HAN: Ranges = &[
    (0x2E80, 0x2E99),
    (0x2E9B, 0x2EF3),
    (0x2F00, 0x2FD5),
    (0x3005, 0x3005),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303B),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF900, 0xFA6D),
    (0xFA70, 0xFAD9),
    (0x16FE2, 0x16FE3),
    (0x16FF0, 0x16FF6),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2B81D),
    (0x2B820, 0x2CEAD),
    (0x2CEB0, 0x2EBE0),
    (0x2EBF0, 0x2EE5D),
    (0x2F800, 0x2FA1D),
    (0x30000, 0x3134A),
    (0x31350, 0x33479),
];

pub(super) fn normalize_locale(locale: &str) -> Cow<'_, str> {
    if !locale
        .bytes()
        .any(|byte| !byte.is_ascii() || byte.is_ascii_uppercase() || byte == b'_')
    {
        return Cow::Borrowed(locale);
    }
    let lower = plaintext::lower(locale);
    if lower.contains('_') {
        Cow::Owned(lower.replace('_', "-"))
    } else {
        Cow::Owned(lower)
    }
}

pub fn resolve_locale(input: &str) -> &'static str {
    let input = input.trim();
    [(HANGUL, "ko"), (KANA, "ja"), (HAN, "zh")]
        .into_iter()
        .find(|(ranges, _)| input.chars().any(|character| contains(ranges, character)))
        .map_or("en", |(_, locale)| locale)
}

fn contains(ranges: Ranges, character: char) -> bool {
    let code = u32::from(character);
    ranges
        .binary_search_by(|&(low, high)| {
            if high < code {
                std::cmp::Ordering::Less
            } else if low > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}
