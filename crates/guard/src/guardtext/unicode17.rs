use std::sync::LazyLock;

use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Category {
    Letter,
    NonspacingMark,
    OtherMark,
    Number,
    Punctuation,
    Symbol,
    Separator,
    Control,
    Format,
    PrivateUse,
    Surrogate,
    Unassigned,
}

const PAGE_SIZE: usize = 256;
const PAGE_COUNT: usize = char::MAX as usize / PAGE_SIZE + 1;

struct CharTable<T> {
    indices: Box<[u16]>,
    pages: Box<[[T; PAGE_SIZE]]>,
}

impl<T: Copy> CharTable<T> {
    fn get(&self, value: char) -> T {
        let code = value as usize;
        let page = self.indices[code / PAGE_SIZE];
        self.pages[usize::from(page)][code % PAGE_SIZE]
    }
}

impl<T: Copy + Default> FromIterator<(char, T)> for CharTable<T> {
    fn from_iter<I: IntoIterator<Item = (char, T)>>(iter: I) -> Self {
        let mut indices = vec![0; PAGE_COUNT];
        let mut pages = vec![[T::default(); PAGE_SIZE]];
        for (value, entry) in iter {
            let code = value as usize;
            let page = &mut indices[code / PAGE_SIZE];
            if *page == 0 {
                *page = u16::try_from(pages.len()).expect("Unicode page index fits in u16");
                pages.push([T::default(); PAGE_SIZE]);
            }
            pages[usize::from(*page)][code % PAGE_SIZE] = entry;
        }
        Self {
            indices: indices.into_boxed_slice(),
            pages: pages.into_boxed_slice(),
        }
    }
}

struct Tables {
    lowercase: CharTable<Option<char>>,
    confusables: CharTable<u16>,
    offsets: Box<[usize]>,
    targets: Box<str>,
    nfd_delta: CharTable<bool>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(load_tables);

fn load_tables() -> Tables {
    let mut targets = String::new();
    let mut offsets = vec![0];
    let confusables = parse_lines(include_str!("unicode17/confusables.txt"), |line| {
        let (from, to) = line.split_once(';')?;
        let index = u16::try_from(offsets.len()).ok()?;
        for field in to.split_whitespace() {
            targets.push(hex_char(field)?);
        }
        offsets.push(targets.len());
        Some((hex_char(from)?, index))
    })
    .collect();
    Tables {
        lowercase: parse_lowercase(include_str!("unicode17/lowercase.txt")),
        confusables,
        offsets: offsets.into_boxed_slice(),
        targets: targets.into_boxed_str(),
        nfd_delta: parse_nfd_delta(include_str!("unicode17/nfd_delta.txt")),
    }
}

fn hex_char(field: &str) -> Option<char> {
    u32::from_str_radix(field.trim(), 16)
        .ok()
        .and_then(char::from_u32)
}

fn parse_lines<T>(
    source: &str,
    mut parse: impl FnMut(&str) -> Option<T>,
) -> impl Iterator<Item = T> {
    source.lines().map(move |line| {
        parse(line).unwrap_or_else(|| panic!("malformed Unicode 17 table line {line:?}"))
    })
}

fn parse_lowercase(source: &str) -> CharTable<Option<char>> {
    parse_lines(source, |line| {
        let (from, to) = line.split_once(';')?;
        Some((hex_char(from)?, Some(hex_char(to)?)))
    })
    .collect()
}

fn parse_nfd_delta(source: &str) -> CharTable<bool> {
    parse_lines(source, |line| {
        Some((hex_char(line.split_once(';')?.1)?, true))
    })
    .collect()
}

const HANGUL_FIRST: char = '\u{ac00}';
const HANGUL_LAST: char = '\u{d7a3}';

const UNICODE_18_ASSIGNED_RANGES: [(u32, u32); 51] = [
    (0x0558, 0x0558),
    (0x058B, 0x058C),
    (0x05C8, 0x05C9),
    (0x0B53, 0x0B54),
    (0x1ADE, 0x1ADF),
    (0x1AEC, 0x1AF0),
    (0x208F, 0x208F),
    (0x209D, 0x209F),
    (0x20C2, 0x20C4),
    (0x2E60, 0x2E63),
    (0xA7DD, 0xA7DD),
    (0xA7E2, 0xA7E2),
    (0xAB6C, 0xAB6D),
    (0x1_07BB, 0x1_07BF),
    (0x1_0EC9, 0x1_0ECF),
    (0x1_0ED9, 0x1_0EEE),
    (0x1_0EF0, 0x1_0EF9),
    (0x1_1B0A, 0x1_1B0A),
    (0x1_1DF0, 0x1_1DF1),
    (0x1_246F, 0x1_246F),
    (0x1_2475, 0x1_247F),
    (0x1_2550, 0x1_2686),
    (0x1_8CD6, 0x1_8CDA),
    (0x1_8D1F, 0x1_8D20),
    (0x1_8E00, 0x1_9191),
    (0x1_91A0, 0x1_91D2),
    (0x1_B123, 0x1_B128),
    (0x1_B168, 0x1_B168),
    (0x1_CED2, 0x1_CED4),
    (0x1_CEDD, 0x1_CEDF),
    (0x1_CEF1, 0x1_CEFD),
    (0x1_D127, 0x1_D128),
    (0x1_D1EB, 0x1_D1FF),
    (0x1_D250, 0x1_D281),
    (0x1_D6A6, 0x1_D6A6),
    (0x1_DB00, 0x1_DB1C),
    (0x1_DF1F, 0x1_DF24),
    (0x1_DF2B, 0x1_DF81),
    (0x1_DF90, 0x1_DF96),
    (0x1_DFCD, 0x1_DFFF),
    (0x1_F1AE, 0x1_F1AE),
    (0x1_F6D9, 0x1_F6D9),
    (0x1_F7DA, 0x1_F7DB),
    (0x1_F7F1, 0x1_F7FF),
    (0x1_FA8B, 0x1_FA8D),
    (0x1_FACC, 0x1_FACC),
    (0x1_FADD, 0x1_FADD),
    (0x1_FAEB, 0x1_FAEB),
    (0x1_FAF9, 0x1_FAFA),
    (0x2_B81E, 0x2_B81E),
    (0x3_D000, 0x3_FC3F),
];

fn is_unicode18_addition(value: char) -> bool {
    let code = u32::from(value);
    UNICODE_18_ASSIGNED_RANGES
        .binary_search_by(|&(start, end)| {
            if code < start {
                std::cmp::Ordering::Greater
            } else if code > end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

pub(super) const fn is_hangul_syllable(value: char) -> bool {
    matches!(value, HANGUL_FIRST..=HANGUL_LAST)
}

pub(super) const fn is_hangul_triplet([a, b, c]: [u8; 3]) -> bool {
    const fn encoded(value: char) -> u32 {
        let mut bytes = [0; 4];
        value.encode_utf8(&mut bytes);
        u32::from_be_bytes(bytes)
    }
    let scalar = u32::from_be_bytes([a, b, c, 0]);
    scalar >= encoded(HANGUL_FIRST) && scalar <= encoded(HANGUL_LAST)
}

pub(super) fn category(value: char) -> Category {
    if is_hangul_syllable(value) {
        return Category::Letter;
    }
    if is_unicode18_addition(value) {
        return Category::Unassigned;
    }
    match CodePointMapData::<GeneralCategory>::new().get(value) {
        GeneralCategory::NonspacingMark => Category::NonspacingMark,
        GeneralCategory::SpacingMark | GeneralCategory::EnclosingMark => Category::OtherMark,
        GeneralCategory::Control => Category::Control,
        GeneralCategory::Format => Category::Format,
        GeneralCategory::PrivateUse => Category::PrivateUse,
        GeneralCategory::Surrogate => Category::Surrogate,
        GeneralCategory::Unassigned => Category::Unassigned,
        other if GeneralCategoryGroup::Letter.contains(other) => Category::Letter,
        other if GeneralCategoryGroup::Number.contains(other) => Category::Number,
        other if GeneralCategoryGroup::Punctuation.contains(other) => Category::Punctuation,
        other if GeneralCategoryGroup::Symbol.contains(other) => Category::Symbol,
        other if GeneralCategoryGroup::Separator.contains(other) => Category::Separator,
        _ => Category::Unassigned,
    }
}

pub(super) fn is_assigned(value: char) -> bool {
    category(value) != Category::Unassigned
}

pub(super) fn is_letter(value: char) -> bool {
    category(value) == Category::Letter
}

pub(super) fn is_mark(value: char) -> bool {
    matches!(
        category(value),
        Category::NonspacingMark | Category::OtherMark
    )
}

pub(super) fn is_nonspacing_mark(value: char) -> bool {
    category(value) == Category::NonspacingMark
}

pub(super) fn is_number(value: char) -> bool {
    category(value) == Category::Number
}

pub(super) fn is_control_or_format(value: char) -> bool {
    matches!(category(value), Category::Control | Category::Format)
}

pub(super) fn is_format(value: char) -> bool {
    category(value) == Category::Format
}

pub(super) fn is_print(value: char) -> bool {
    if value.is_ascii() {
        return !value.is_ascii_control();
    }
    matches!(
        category(value),
        Category::Letter
            | Category::NonspacingMark
            | Category::OtherMark
            | Category::Number
            | Category::Punctuation
            | Category::Symbol
    )
}

pub(super) const fn is_space(value: char) -> bool {
    matches!(
        value,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{85}' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

pub(super) fn to_lower(value: char) -> char {
    if value.is_ascii() {
        return value.to_ascii_lowercase();
    }
    TABLES.lowercase.get(value).unwrap_or(value)
}

pub(super) fn confusable(value: char) -> Option<&'static str> {
    let tables = &*TABLES;
    let index = usize::from(tables.confusables.get(value));
    let start = tables.offsets[index.checked_sub(1)?];
    Some(&tables.targets[start..tables.offsets[index]])
}

pub(super) fn in_nfd_delta(value: char) -> bool {
    TABLES.nfd_delta.get(value)
}

#[cfg(test)]
mod tests;
