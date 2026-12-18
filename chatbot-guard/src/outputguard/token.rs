use std::sync::LazyLock;

type CodeRange = (u32, u32);
type CategoryLine<'a> = (u32, u32, &'a str);

static TOKEN_RANGES: LazyLock<Vec<CodeRange>> =
    LazyLock::new(|| token_ranges(include_str!("../guardtext/unicode17/general_category.txt")));

fn token_ranges(source: &str) -> Vec<CodeRange> {
    let mut ranges: Vec<CodeRange> = Vec::new();
    for line in source.lines() {
        let (start, end, category) = category_line(line)
            .unwrap_or_else(|| panic!("malformed Unicode 17 category line {line:?}"));
        if !matches!(category.as_bytes().first(), Some(b'L' | b'N' | b'M')) {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.1 + 1 == start => last.1 = end,
            _ => ranges.push((start, end)),
        }
    }
    ranges
}

fn category_line(line: &str) -> Option<CategoryLine<'_>> {
    let mut fields = line.split(';');
    let start = u32::from_str_radix(fields.next()?, 16).ok()?;
    let end = u32::from_str_radix(fields.next()?, 16).ok()?;
    Some((start, end, fields.next()?))
}

pub(super) fn is_token_char(value: char) -> bool {
    if value.is_ascii() {
        return value.is_ascii_alphanumeric();
    }
    let code = u32::from(value);
    let index = TOKEN_RANGES.partition_point(|&(_, end)| end < code);
    TOKEN_RANGES
        .get(index)
        .is_some_and(|&(start, _)| start <= code)
}
