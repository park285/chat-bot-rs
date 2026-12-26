use std::sync::LazyLock;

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
type CategoryRange = (usize, usize, Category);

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
    categories: CharTable<Category>,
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
        categories: parse_categories(include_str!("unicode17/general_category.txt")),
        lowercase: parse_lowercase(include_str!("unicode17/lowercase.txt")),
        confusables,
        offsets: offsets.into_boxed_slice(),
        targets: targets.into_boxed_str(),
        nfd_delta: parse_nfd_delta(include_str!("unicode17/nfd_delta.txt")),
    }
}

fn parse_categories(source: &str) -> CharTable<Category> {
    let mut ranges = parse_lines(source, category_line).peekable();
    let mut pages = vec![[Category::Unassigned; PAGE_SIZE]];
    let mut indices = vec![0; PAGE_COUNT];
    for (page, slot) in indices.iter_mut().enumerate() {
        let first = page * PAGE_SIZE;
        let last = first + PAGE_SIZE - 1;
        let mut entries = [Category::Unassigned; PAGE_SIZE];
        while let Some(&(start, end, category)) = ranges.peek()
            && start <= last
        {
            entries[start.saturating_sub(first)..=end.min(last) - first].fill(category);
            if end > last {
                break;
            }
            ranges.next();
        }
        let index = pages
            .iter()
            .position(|block| *block == entries)
            .unwrap_or_else(|| {
                pages.push(entries);
                pages.len() - 1
            });
        *slot = u16::try_from(index).expect("Unicode page index fits in u16");
    }
    CharTable {
        indices: indices.into_boxed_slice(),
        pages: pages.into_boxed_slice(),
    }
}

fn hex_char(field: &str) -> Option<char> {
    u32::from_str_radix(field.trim(), 16)
        .ok()
        .and_then(char::from_u32)
}

fn hex_code(field: &str) -> Option<usize> {
    usize::from_str_radix(field.trim(), 16).ok()
}

fn category_code(code: &str) -> Option<Category> {
    let category = match code {
        "Mn" => Category::NonspacingMark,
        "Mc" | "Me" => Category::OtherMark,
        "Cc" => Category::Control,
        "Cf" => Category::Format,
        "Co" => Category::PrivateUse,
        "Cs" => Category::Surrogate,
        _ => match code.as_bytes().first()? {
            b'L' => Category::Letter,
            b'N' => Category::Number,
            b'P' => Category::Punctuation,
            b'S' => Category::Symbol,
            b'Z' => Category::Separator,
            _ => return None,
        },
    };
    Some(category)
}

fn parse_lines<T>(
    source: &str,
    mut parse: impl FnMut(&str) -> Option<T>,
) -> impl Iterator<Item = T> {
    source.lines().map(move |line| {
        parse(line).unwrap_or_else(|| panic!("malformed Unicode 17 table line {line:?}"))
    })
}

fn category_line(line: &str) -> Option<CategoryRange> {
    let mut fields = line.split(';');
    let start = hex_code(fields.next()?)?;
    let end = hex_code(fields.next()?)?;
    Some((start, end, category_code(fields.next()?)?))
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
    TABLES.categories.get(value)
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
