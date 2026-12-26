use std::sync::LazyLock;

use regex::Regex;

use super::base64::is_readable_bytes;
use super::decode::{MAX_DECODE_SCANS, Span};
use super::{html, unicode17};

const MAX_HTML_ENTITY_NAME_BYTES: usize = 31;
const MAX_LEGACY_HTML_ENTITY_BYTES: usize = 6;
pub(super) const MIN_BARE_HEX_DIGITS: usize = 16;
const HEX_MARKER: &str = "hex:";

pub(super) static HEX_PAYLOAD: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?i)(?:^|(?-u:\b))hex[\t\n\f\r ]*:[\t\n\f\r ]*((?:[0-9a-f]{2}[\t\n\f\r ,:-]*){3,}[0-9a-f]{2})(?:[^0-9a-f]|$)",
    )
});

pub(super) static SHORT_HEX_PAYLOAD: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?i)(?:^|(?-u:\b))hex[\t\n\f\r ]*:[\t\n\f\r ]*([0-9a-f]{2}(?:[\t\n\f\r ,:-]*[0-9a-f]{2})*)(?:[^0-9a-f]|$)",
    )
});

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|error| panic!("invalid guardtext hex pattern: {error}"))
}

pub(super) fn hex_spans(input: &str, pattern: &Regex, limit: usize) -> Vec<Span> {
    pattern
        .captures_iter(input)
        .take(limit)
        .filter_map(|captures| captures.get(1))
        .map(|payload| Span::new(payload.start(), payload.end()))
        .collect()
}

pub(super) fn standard_hex_spans(input: &str, pattern: &Regex) -> Vec<Span> {
    hex_spans(input, pattern, MAX_DECODE_SCANS + 1)
}

pub(super) const fn is_hex(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

pub(super) fn all_hex(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| is_hex(byte))
}

pub(super) fn contains_hex_fold(input: &str) -> bool {
    input
        .as_bytes()
        .windows(3)
        .any(|window| window.eq_ignore_ascii_case(b"hex"))
}

pub(super) fn has_hex_fold_at(bytes: &[u8], index: usize) -> bool {
    index + 2 < bytes.len() && bytes[index..index + 3].eq_ignore_ascii_case(b"hex")
}

const fn percent_at(bytes: &[u8], index: usize) -> bool {
    index + 2 < bytes.len()
        && bytes[index] == b'%'
        && is_hex(bytes[index + 1])
        && is_hex(bytes[index + 2])
}

pub(super) fn percent_spans(input: &str) -> Vec<Span> {
    let bytes = input.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index + 2 < bytes.len() && spans.len() <= MAX_DECODE_SCANS {
        if !percent_at(bytes, index) {
            index += 1;
            continue;
        }
        let start = index;
        while percent_at(bytes, index) {
            index += 3;
        }
        spans.push(Span::new(start, index));
    }
    spans
}

pub(super) fn html_entity_spans(input: &str) -> Vec<Span> {
    let bytes = input.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index < bytes.len() && spans.len() <= MAX_DECODE_SCANS {
        if bytes[index] == b'&'
            && let Some(end) = supported_html_entity_end(input, index)
        {
            spans.push(Span::new(index, end));
            index = end;
            continue;
        }
        index += 1;
    }
    spans
}

pub(super) fn supported_html_entity_end(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let marker = *bytes.get(start + 1)?;
    if marker == b'#' {
        return numeric_html_entity_end(bytes, start);
    }
    let mut end = start + 1;
    while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
        end += 1;
    }
    if end == start + 1 {
        return None;
    }
    if bytes.get(end) == Some(&b';')
        && end - start - 1 <= MAX_HTML_ENTITY_NAME_BYTES
        && html::changes(&input[start..=end])
    {
        return Some(end + 1);
    }
    let legacy_end = end.min(start + 1 + MAX_LEGACY_HTML_ENTITY_BYTES);
    html::changes(&input[start..legacy_end]).then_some(legacy_end)
}

fn numeric_html_entity_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.len() - start <= 3 {
        return None;
    }
    let mut position = start + 2;
    let hexadecimal = matches!(bytes.get(position), Some(b'x' | b'X'));
    if hexadecimal {
        position += 1;
    }
    let digits = position;
    while position < bytes.len()
        && (bytes[position].is_ascii_digit() || (hexadecimal && is_hex(bytes[position])))
    {
        position += 1;
    }
    if position == digits {
        return None;
    }
    if bytes.get(position) == Some(&b';') {
        position += 1;
    }
    Some(position)
}

const fn simple_json_escape(escaped: u8) -> Option<char> {
    match escaped {
        b'"' | b'\\' | b'/' => Some(escaped as char),
        b'b' => Some('\u{8}'),
        b'f' => Some('\u{c}'),
        b'n' => Some('\n'),
        b'r' => Some('\r'),
        b't' => Some('\t'),
        _ => None,
    }
}

pub(super) fn json_escape_spans(input: &str) -> Vec<Span> {
    let bytes = input.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() && spans.len() <= MAX_DECODE_SCANS {
        match json_escape_end(bytes, index) {
            Some(end) => {
                spans.push(Span::new(index, end));
                index = end;
            }
            None => index += 1,
        }
    }
    spans
}

fn json_escape_end(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes[index] != b'\\' {
        return None;
    }
    if simple_json_escape(bytes[index + 1]).is_some() {
        return Some(index + 2);
    }
    if bytes[index + 1] != b'u'
        || index + 5 >= bytes.len()
        || !all_hex(&bytes[index + 2..index + 6])
    {
        return None;
    }
    Some(decode_unicode_escape(&bytes[index..]).map_or(index + 6, |(_, consumed)| index + consumed))
}

fn parse_escape_value(digits: &[u8]) -> Option<i64> {
    let (negative, digits) = match digits.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, digits),
    };
    if digits.is_empty() || !all_hex(digits) {
        return None;
    }
    let text = std::str::from_utf8(digits).ok()?;
    let value = i64::from_str_radix(text, 16).ok()?;
    Some(if negative { -value } else { value })
}

fn escape_char(value: i64) -> char {
    u32::try_from(value)
        .ok()
        .and_then(char::from_u32)
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

pub(super) fn decode_unicode_escape(bytes: &[u8]) -> Option<(char, usize)> {
    let value = parse_escape_value(bytes.get(2..6)?)?;
    if !(0xd800..=0xdfff).contains(&value) {
        return Some((escape_char(value), 6));
    }
    if value >= 0xdc00 || bytes.get(6..8) != Some(b"\\u".as_slice()) {
        return None;
    }
    let low = parse_escape_value(bytes.get(8..12)?)?;
    if !(0xdc00..=0xdfff).contains(&low) {
        return None;
    }
    Some((
        escape_char(0x10000 + ((value - 0xd800) << 10) + low - 0xdc00),
        12,
    ))
}

pub(super) fn decode_json_string_escapes(input: &str) -> Option<String> {
    if !input.contains('\\') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut changed = false;
    let mut last = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'\\' || index + 1 >= bytes.len() {
            index += 1;
            continue;
        }
        let decoded = simple_json_escape(bytes[index + 1])
            .map(|value| (value, 2))
            .or_else(|| {
                (bytes[index + 1] == b'u')
                    .then(|| decode_unicode_escape(&bytes[index..]))
                    .flatten()
            });
        let Some((value, consumed)) = decoded else {
            index += 2;
            continue;
        };
        output.push_str(&input[last..index]);
        output.push(value);
        changed = true;
        index += consumed;
        last = index;
    }
    output.push_str(&input[last..]);
    changed.then_some(output)
}

pub(super) fn decode_percent_runs(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut index = 0;
    while index < bytes.len() {
        if !percent_at(bytes, index) {
            output.push(bytes[index]);
            index += 1;
            continue;
        }
        let start = index;
        let mut data = Vec::new();
        while percent_at(bytes, index) {
            data.push(hex_byte(bytes[index + 1], bytes[index + 2]));
            index += 3;
        }
        if is_readable_bytes(&data) {
            output.extend_from_slice(&data);
            changed = true;
        } else {
            output.extend_from_slice(&bytes[start..index]);
        }
    }
    String::from_utf8(output).ok().filter(|_| changed)
}

fn hex_nibble(byte: u8) -> u8 {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
        .unwrap_or_default()
}

fn hex_byte(high: u8, low: u8) -> u8 {
    hex_nibble(high) << 4 | hex_nibble(low)
}

pub(super) fn decode_hex_digits(digits: &[u8]) -> Option<Vec<u8>> {
    if !digits.len().is_multiple_of(2) || !all_hex(digits) {
        return None;
    }
    let (pairs, _) = digits.as_chunks::<2>();
    Some(
        pairs
            .iter()
            .map(|&[high, low]| hex_byte(high, low))
            .collect(),
    )
}

pub(super) fn decode_hex_payload(input: &str) -> Option<Vec<u8>> {
    let cleaned: String = input
        .chars()
        .filter(|&value| !(unicode17::is_space(value) || matches!(value, ',' | ':' | '-')))
        .collect();
    decode_hex_digits(cleaned.as_bytes())
}

pub(super) fn decode_hex_readable(input: &str) -> Option<String> {
    decode_hex_payload(input).and_then(super::base64::readable_text)
}

const fn is_hex_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub(super) fn is_bare_hex_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    let digits = if bytes.len() > 2 && bytes[0] == b'0' && matches!(bytes[1], b'x' | b'X') {
        &bytes[2..]
    } else {
        bytes
    };
    digits.len() >= MIN_BARE_HEX_DIGITS && all_hex(digits)
}

struct BareHexToken {
    start: usize,
    digits: usize,
    end: usize,
}

fn next_readable_bare_hex(text: &str, from: usize) -> Option<BareHexToken> {
    let bytes = text.as_bytes();
    let mut start = from;
    while start < bytes.len() {
        if !is_hex_token_byte(bytes[start]) {
            start += 1;
            continue;
        }
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|&&byte| is_hex_token_byte(byte))
                .count();
        let prefixed =
            end - start > 2 && bytes[start] == b'0' && matches!(bytes[start + 1], b'x' | b'X');
        let token = BareHexToken {
            start,
            digits: if prefixed { start + 2 } else { start },
            end,
        };
        if readable_bare_hex(text, &token) {
            return Some(token);
        }
        start = end;
    }
    None
}

pub(super) fn has_readable_bare_hex(text: &str) -> bool {
    next_readable_bare_hex(text, 0).is_some()
}

fn readable_bare_hex(text: &str, token: &BareHexToken) -> bool {
    let digits = &text.as_bytes()[token.digits..token.end];
    if digits.len() < MIN_BARE_HEX_DIGITS || contextual_hex_start(text, token.start) != token.start
    {
        return false;
    }
    decode_hex_digits(digits)
        .and_then(super::base64::readable_text)
        .is_some_and(|decoded| decoded.chars().any(unicode17::is_letter))
}

pub(super) fn mark_readable_bare_hex(text: &str) -> String {
    let mut marked = String::with_capacity(text.len() + HEX_MARKER.len());
    let mut last = 0;
    while let Some(token) = next_readable_bare_hex(text, last) {
        marked.push_str(&text[last..token.start]);
        marked.push_str(HEX_MARKER);
        marked.push_str(&text[token.digits..token.end]);
        last = token.end;
    }
    marked.push_str(&text[last..]);
    marked
}

pub(super) const fn is_context_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

const fn skip_context_space_back(bytes: &[u8], mut position: usize) -> usize {
    while position > 0 && is_context_space(bytes[position - 1]) {
        position -= 1;
    }
    position
}

pub(super) fn contextual_hex_start(input: &str, payload_start: usize) -> usize {
    let bytes = input.as_bytes();
    let position = skip_context_space_back(bytes, payload_start);
    if position == 0 || bytes[position - 1] != b':' {
        return payload_start;
    }
    let position = skip_context_space_back(bytes, position - 1);
    if position < 3 || !bytes[position - 3..position].eq_ignore_ascii_case(b"hex") {
        return payload_start;
    }
    position - 3
}
