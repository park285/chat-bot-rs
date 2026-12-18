use std::collections::{HashMap, HashSet};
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

type CategoryRange = (u32, u32, Category);

struct Tables {
    categories: Vec<CategoryRange>,
    latin1: [Category; 256],
    lowercase: HashMap<char, char>,
    confusables: HashMap<char, String>,
    nfd_delta: HashSet<char>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(load_tables);

fn load_tables() -> Tables {
    let categories = parse_categories(include_str!("unicode17/general_category.txt"));
    let mut latin1 = [Category::Unassigned; 256];
    for (code, slot) in (0_u32..).zip(latin1.iter_mut()) {
        *slot = lookup_category(&categories, code);
    }
    Tables {
        categories,
        latin1,
        lowercase: parse_lowercase(include_str!("unicode17/lowercase.txt")),
        confusables: parse_confusables(include_str!("unicode17/confusables.txt")),
        nfd_delta: parse_nfd_delta(include_str!("unicode17/nfd_delta.txt")),
    }
}

fn hex_char(field: &str) -> Option<char> {
    u32::from_str_radix(field.trim(), 16)
        .ok()
        .and_then(char::from_u32)
}

fn hex_code(field: &str) -> Option<u32> {
    u32::from_str_radix(field.trim(), 16).ok()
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

type LineParser<T> = fn(&str) -> Option<T>;

fn parse_lines<T, C: FromIterator<T>>(source: &str, parse: LineParser<T>) -> C {
    source
        .lines()
        .map(|line| {
            parse(line).unwrap_or_else(|| panic!("malformed Unicode 17 table line {line:?}"))
        })
        .collect()
}

fn category_line(line: &str) -> Option<CategoryRange> {
    let mut fields = line.split(';');
    let start = hex_code(fields.next()?)?;
    let end = hex_code(fields.next()?)?;
    Some((start, end, category_code(fields.next()?)?))
}

fn parse_categories(source: &str) -> Vec<CategoryRange> {
    parse_lines(source, category_line)
}

fn parse_lowercase(source: &str) -> HashMap<char, char> {
    parse_lines(source, |line| {
        let (from, to) = line.split_once(';')?;
        Some((hex_char(from)?, hex_char(to)?))
    })
}

fn parse_confusables(source: &str) -> HashMap<char, String> {
    parse_lines(source, |line| {
        let (from, to) = line.split_once(';')?;
        let target = to
            .split_whitespace()
            .map(hex_char)
            .collect::<Option<String>>()?;
        Some((hex_char(from)?, target))
    })
}

fn parse_nfd_delta(source: &str) -> HashSet<char> {
    parse_lines(source, |line| hex_char(line.split_once(';')?.1))
}

fn lookup_category(categories: &[CategoryRange], code: u32) -> Category {
    let index = categories.partition_point(|&(_, end, _)| end < code);
    match categories.get(index) {
        Some(&(start, _, category)) if start <= code => category,
        _ => Category::Unassigned,
    }
}

pub(super) fn category(value: char) -> Category {
    let tables = &*TABLES;
    let code = u32::from(value);
    usize::try_from(code)
        .ok()
        .and_then(|index| tables.latin1.get(index).copied())
        .unwrap_or_else(|| lookup_category(&tables.categories, code))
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

pub(super) fn is_separator(value: char) -> bool {
    category(value) == Category::Separator
}

pub(super) fn is_punct_or_symbol(value: char) -> bool {
    matches!(category(value), Category::Punctuation | Category::Symbol)
}

pub(super) fn is_print(value: char) -> bool {
    value == ' '
        || matches!(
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
    TABLES.lowercase.get(&value).copied().unwrap_or(value)
}

pub(super) fn confusable(value: char) -> Option<&'static str> {
    TABLES.confusables.get(&value).map(String::as_str)
}

pub(super) fn in_nfd_delta(value: char) -> bool {
    TABLES.nfd_delta.contains(&value)
}
