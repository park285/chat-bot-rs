use std::borrow::Cow;

use html5ever::data::{C1_REPLACEMENTS, NAMED_ENTITIES};

const LONGEST_LEGACY_ENTITY: usize = 6;
const EXPANDING_ENTITIES: [&str; 2] = ["nLt;", "nGt;"];
const C1_FIRST: i32 = 0x80;
const C1_LAST: i32 = 0x9f;

enum Entity {
    Single(char),
    Pair(char, char),
}

fn lookup(name: &str) -> Option<Entity> {
    if EXPANDING_ENTITIES.contains(&name) {
        return None;
    }
    let &(first, second) = NAMED_ENTITIES.get(name)?;
    let first = char::from_u32(first).filter(|&value| value != '\0')?;
    if second == 0 {
        return Some(Entity::Single(first));
    }
    char::from_u32(second).map(|second| Entity::Pair(first, second))
}

fn lookup_single(name: &str) -> Option<char> {
    match lookup(name)? {
        Entity::Single(value) => Some(value),
        Entity::Pair(..) => None,
    }
}

pub(super) fn unescape(input: &str) -> Cow<'_, str> {
    let Some(first) = input.find('&') else {
        return Cow::Borrowed(input);
    };
    let mut output = String::with_capacity(input.len());
    output.push_str(&input[..first]);
    let mut rest = &input[first..];
    while !rest.is_empty() {
        let consumed = if rest.starts_with('&') {
            unescape_entity(rest, &mut output)
        } else {
            let plain = rest.find('&').unwrap_or(rest.len());
            output.push_str(&rest[..plain]);
            plain
        };
        rest = &rest[consumed..];
    }
    Cow::Owned(output)
}

pub(super) fn changes(input: &str) -> bool {
    matches!(unescape(input), Cow::Owned(decoded) if decoded != input)
}

fn unescape_entity(entity: &str, output: &mut String) -> usize {
    let bytes = entity.as_bytes();
    if bytes.len() <= 1 {
        output.push('&');
        return 1;
    }
    if bytes[1] == b'#' {
        return unescape_numeric(bytes, output);
    }
    unescape_named(entity, output)
}

fn numeric_digit(value: u8, hexadecimal: bool) -> Option<i32> {
    let radix = if hexadecimal { 16 } else { 10 };
    char::from(value)
        .to_digit(radix)
        .and_then(|digit| i32::try_from(digit).ok())
}

fn unescape_numeric(bytes: &[u8], output: &mut String) -> usize {
    if bytes.len() <= 3 {
        output.push('&');
        return 1;
    }
    let hexadecimal = matches!(bytes[2], b'x' | b'X');
    let base = if hexadecimal { 16 } else { 10 };
    let mut index = if hexadecimal { 3 } else { 2 };
    let mut value: i32 = 0;
    while let Some(&current) = bytes.get(index) {
        index += 1;
        if let Some(digit) = numeric_digit(current, hexadecimal) {
            value = value.wrapping_mul(base).wrapping_add(digit);
            continue;
        }
        if current != b';' {
            index -= 1;
        }
        break;
    }
    if index <= 3 {
        output.push('&');
        return 1;
    }
    output.push(numeric_char(value));
    index
}

fn numeric_char(value: i32) -> char {
    if (C1_FIRST..=C1_LAST).contains(&value) {
        let offset = usize::try_from(value - C1_FIRST).unwrap_or_default();
        let fallback = u32::try_from(value).ok().and_then(char::from_u32);
        return C1_REPLACEMENTS[offset]
            .or(fallback)
            .unwrap_or(char::REPLACEMENT_CHARACTER);
    }
    u32::try_from(value)
        .ok()
        .filter(|&code| code != 0)
        .and_then(char::from_u32)
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

fn named_end(bytes: &[u8]) -> usize {
    let mut index = 1;
    while let Some(&current) = bytes.get(index) {
        index += 1;
        if current.is_ascii_alphanumeric() {
            continue;
        }
        if current != b';' {
            index -= 1;
        }
        break;
    }
    index
}

fn unescape_named(entity: &str, output: &mut String) -> usize {
    let end = named_end(entity.as_bytes());
    let name = &entity[1..end];
    if name.is_empty() {
        output.push_str(&entity[..end]);
        return end;
    }
    match lookup(name) {
        Some(Entity::Single(value)) => {
            output.push(value);
            return end;
        }
        Some(Entity::Pair(first, second)) => {
            output.push(first);
            output.push(second);
            return end;
        }
        None => {}
    }
    let longest = (name.len() - 1).min(LONGEST_LEGACY_ENTITY);
    for prefix in (2..=longest).rev() {
        if let Some(value) = lookup_single(&name[..prefix]) {
            output.push(value);
            return prefix + 1;
        }
    }
    output.push_str(&entity[..end]);
    end
}
