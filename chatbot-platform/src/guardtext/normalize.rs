use std::borrow::Cow;
use std::sync::LazyLock;

use super::base64::is_base64_char;
use super::escapes::{is_bare_hex_line, mark_readable_bare_hex};
use super::{confusables, jamo, normal_form, unicode17};

const JOIN_MAX_RUN: usize = 4;
const COMPAT_JAMO_FIRST: char = '\u{3130}';
const COMPAT_JAMO_LAST: char = '\u{318f}';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Views {
    pub raw: String,
    pub norm: String,
    pub joined: String,
}

static ASCII_REPLACEMENT: LazyLock<[String; 128]> = LazyLock::new(|| {
    std::array::from_fn(
        |index| match char::from_u32(u32::try_from(index).unwrap_or(0)) {
            Some(' ') | None => " ".to_owned(),
            Some(value) => {
                let nfkc = normal_form::nfkc(value.encode_utf8(&mut [0; 4]));
                post_process(&preserve_korean(&nfkc), true)
            }
        },
    )
});

pub(super) static ASCII_FAST_PATH: LazyLock<[bool; 128]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        char::from_u32(u32::try_from(index).unwrap_or(0)).is_some_and(is_fast_path_char)
    })
});

fn is_fast_path_char(value: char) -> bool {
    if unicode17::is_mark(value) {
        return false;
    }
    let text = value.to_string();
    confusables::skeleton(&text) == text && normal_form::nfkc(&text) == text
}

fn ascii_replacement(value: u8) -> &'static str {
    ASCII_REPLACEMENT
        .get(usize::from(value))
        .map_or("", String::as_str)
}

pub fn normalize_ascii_byte_replacement(value: u8) -> Option<&'static str> {
    value.is_ascii().then(|| ascii_replacement(value))
}

pub fn normalize_views(text: &str) -> Views {
    let raw = compose_jamo_sequences(text).into_owned();
    let norm = normalize(&raw);
    let joined = join_short_separators(&norm, JOIN_MAX_RUN);
    Views { raw, norm, joined }
}

pub fn normalize_view(text: &str) -> String {
    normalize(&compose_jamo_sequences(text))
}

pub fn normalize(text: &str) -> String {
    normalize_with_edges(text, true)
}

pub fn normalize_fragment(text: &str) -> String {
    normalize_with_edges(text, false)
}

fn normalize_with_edges(text: &str, trim_edges: bool) -> String {
    if text.is_ascii() {
        return normalize_fast_ascii(&fold_disguised_capital_i(text), trim_edges);
    }
    if let Some(normalized) = normalize_fast_hangul_ascii(text, trim_edges) {
        return normalized;
    }
    let nfkc = normal_form::nfkc(text);
    post_process(&preserve_korean(&nfkc), trim_edges)
}

fn fold_disguised_capital_i(text: &str) -> Cow<'_, str> {
    if !text.contains('I') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut folded = String::with_capacity(text.len());
    let mut changed = false;
    let mut after_lower = false;
    for (index, value) in text.char_indices() {
        let next = bytes.get(index + 1).copied();
        if value == 'I' && after_lower && next != Some(b'n') && next != Some(b'g') {
            folded.push('l');
            changed = true;
            continue;
        }
        folded.push(value);
        after_lower = value.is_ascii_lowercase();
    }
    if changed {
        Cow::Owned(folded)
    } else {
        Cow::Borrowed(text)
    }
}

fn ascii_needs_rewrite(text: &str, trim_edges: bool) -> bool {
    let mut last_space = false;
    for (index, &value) in text.as_bytes().iter().enumerate() {
        let replacement = ascii_replacement(value);
        if replacement.is_empty() || replacement.as_bytes() != [value] {
            return true;
        }
        if replacement == " " {
            if (trim_edges && index == 0) || last_space {
                return true;
            }
            last_space = true;
            continue;
        }
        last_space = false;
    }
    trim_edges && last_space
}

fn normalize_fast_ascii(text: &str, trim_edges: bool) -> String {
    if !ascii_needs_rewrite(text, trim_edges) {
        return text.to_owned();
    }
    let mut normalized = String::with_capacity(text.len());
    if write_normalized_ascii(&mut normalized, text, trim_edges, false) && !trim_edges {
        normalized.push(' ');
    }
    normalized
}

fn write_normalized_ascii(
    normalized: &mut String,
    text: &str,
    trim_edges: bool,
    mut pending_space: bool,
) -> bool {
    for &value in text.as_bytes() {
        let replacement = ascii_replacement(value);
        if replacement.is_empty() {
            continue;
        }
        if replacement == " " {
            pending_space = !normalized.is_empty() || !trim_edges;
            continue;
        }
        if pending_space {
            normalized.push(' ');
            pending_space = false;
        }
        normalized.push_str(replacement);
    }
    pending_space
}

fn normalize_fast_hangul_ascii(text: &str, trim_edges: bool) -> Option<String> {
    if text
        .chars()
        .any(|value| !value.is_ascii() && !is_hangul_syllable(value))
    {
        return None;
    }
    let mut normalized = String::with_capacity(text.len());
    let mut pending_space = false;
    let mut rest = text;
    while !rest.is_empty() {
        let ascii_len = rest
            .find(|value: char| !value.is_ascii())
            .unwrap_or(rest.len());
        let (ascii, tail) = rest.split_at(ascii_len);
        let folded = fold_disguised_capital_i(ascii);
        pending_space = write_normalized_ascii(&mut normalized, &folded, trim_edges, pending_space);
        let hangul_len = tail
            .find(|value: char| value.is_ascii())
            .unwrap_or(tail.len());
        let (hangul, remaining) = tail.split_at(hangul_len);
        if !hangul.is_empty() && pending_space {
            normalized.push(' ');
            pending_space = false;
        }
        normalized.push_str(hangul);
        rest = remaining;
    }
    if pending_space && !trim_edges {
        normalized.push(' ');
    }
    Some(normalized)
}

const fn is_hangul_syllable(value: char) -> bool {
    matches!(value, '\u{ac00}'..='\u{d7a3}')
}

const fn is_compat_jamo(value: char) -> bool {
    matches!(value, COMPAT_JAMO_FIRST..=COMPAT_JAMO_LAST)
}

fn can_skip_non_korean(run: &str) -> bool {
    run.bytes().all(|value| {
        ASCII_FAST_PATH
            .get(usize::from(value))
            .copied()
            .unwrap_or(false)
    })
}

fn push_confusable_slice(result: &mut String, slice: &str) {
    if slice.is_empty() {
        return;
    }
    let guarded = if slice.contains('I') {
        Cow::Owned(slice.replace('I', "i"))
    } else {
        Cow::Borrowed(slice)
    };
    let skeleton = confusables::skeleton(&guarded);
    for value in normal_form::nfkc(&skeleton).chars() {
        result.push(if value == '\u{28d}' { 'm' } else { value });
    }
}

fn push_non_korean(result: &mut String, buffer: &str) {
    if buffer.is_empty() {
        return;
    }
    let run = fold_disguised_capital_i(buffer);
    if can_skip_non_korean(&run) {
        result.push_str(&run);
        return;
    }
    let mut start = 0;
    for (index, matched) in run.match_indices(['m', 'M']) {
        push_confusable_slice(result, &run[start..index]);
        result.push_str(matched);
        start = index + matched.len();
    }
    push_confusable_slice(result, &run[start..]);
}

pub(super) fn preserve_korean(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut buffer = String::new();
    for value in text.chars() {
        if is_hangul_syllable(value) || is_compat_jamo(value) {
            push_non_korean(&mut result, &buffer);
            buffer.clear();
            result.push(value);
            continue;
        }
        buffer.push(value);
    }
    push_non_korean(&mut result, &buffer);
    result
}

pub(super) fn post_process(text: &str, trim_edges: bool) -> String {
    let mut builder = String::with_capacity(text.len());
    let mut last_space = false;
    for value in text.chars() {
        if unicode17::is_control_or_format(value) {
            continue;
        }
        let lower = unicode17::to_lower(value);
        if unicode17::is_space(lower) || unicode17::is_separator(lower) {
            if !last_space {
                builder.push(' ');
                last_space = true;
            }
            continue;
        }
        builder.push(lower);
        last_space = false;
    }
    if trim_edges {
        trim_space(&builder).to_owned()
    } else {
        builder
    }
}

pub(super) fn trim_space(text: &str) -> &str {
    text.trim_matches(unicode17::is_space)
}

pub(super) fn strip_control_chars(text: &str) -> String {
    text.chars()
        .filter(|&value| !unicode17::is_control_or_format(value))
        .collect()
}

fn is_format_or_nonspacing(value: char) -> bool {
    unicode17::is_format(value) || unicode17::is_nonspacing_mark(value)
}

pub fn strip_format_and_combining(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !text.chars().any(is_format_or_nonspacing) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .filter(|&value| !is_format_or_nonspacing(value))
            .collect(),
    )
}

pub fn sanitize_utf8(bytes: &[u8]) -> Cow<'_, str> {
    let mut sanitized = String::new();
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) if sanitized.is_empty() && valid.len() == bytes.len() => {
                return Cow::Borrowed(valid);
            }
            Ok(valid) => {
                sanitized.push_str(valid);
                return Cow::Owned(sanitized);
            }
            Err(error) => {
                let (valid, invalid) = rest.split_at(error.valid_up_to());
                sanitized.push_str(std::str::from_utf8(valid).unwrap_or_default());
                sanitized.push(char::REPLACEMENT_CHARACTER);
                rest = invalid.get(1..).unwrap_or_default();
            }
        }
    }
}

pub(super) fn is_join_separator(value: char) -> bool {
    unicode17::is_space(value)
        || unicode17::is_separator(value)
        || unicode17::is_punct_or_symbol(value)
}

pub(super) fn is_wordish(value: char) -> bool {
    unicode17::is_letter(value) || unicode17::is_number(value) || unicode17::is_mark(value)
}

pub fn join_short_separators(text: &str, max_run: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut joined = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        if !is_join_separator(chars[index]) {
            joined.push(chars[index]);
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && is_join_separator(chars[index]) {
            index += 1;
        }
        let joinable = start > 0
            && is_wordish(chars[start - 1])
            && chars.get(index).is_some_and(|&next| is_wordish(next))
            && index - start <= max_run;
        if !joinable && !joined.ends_with(' ') {
            joined.push(' ');
        }
    }
    trim_space(&joined).to_owned()
}

pub fn compose_jamo_sequences(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !text.chars().any(is_compat_jamo) {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut jamos: Vec<char> = Vec::new();
    for value in text.chars() {
        if is_compat_jamo(value) {
            jamos.push(value);
            continue;
        }
        flush_jamo(&mut result, &mut jamos);
        result.push(value);
    }
    flush_jamo(&mut result, &mut jamos);
    Cow::Owned(result)
}

fn flush_jamo(result: &mut String, jamos: &mut Vec<char>) {
    if jamos.is_empty() {
        return;
    }
    match jamo::compose(jamos) {
        Some(composed) => result.push_str(&composed),
        None => result.extend(jamos.iter()),
    }
    jamos.clear();
}

fn decode_json_whitespace_escapes(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut decoded = String::with_capacity(text.len());
    let mut last = 0;
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] != b'\\' {
            index += 1;
            continue;
        }
        let replacement = match bytes[index + 1] {
            b'n' => Some('\n'),
            b'r' => Some('\r'),
            b't' => Some('\t'),
            _ => None,
        };
        if let Some(replacement) = replacement {
            decoded.push_str(&text[last..index]);
            decoded.push(replacement);
            last = index + 2;
        }
        index += 2;
    }
    decoded.push_str(&text[last..]);
    Cow::Owned(decoded)
}

fn wraps_base64_line(previous: &str, line: &str) -> bool {
    if previous.is_empty()
        || line.is_empty()
        || !previous
            .as_bytes()
            .last()
            .is_some_and(|&byte| is_base64_char(byte))
    {
        return false;
    }
    if is_bare_hex_line(line) && !is_bare_hex_line(previous) {
        return false;
    }
    let bytes = line.as_bytes();
    let padding = bytes
        .iter()
        .rev()
        .take(2)
        .take_while(|&&byte| byte == b'=')
        .count();
    let end = bytes.len() - padding;
    end > 0 && bytes[..end].iter().all(|&byte| is_base64_char(byte))
}

pub(super) fn normalize_encoding_syntax(text: &str) -> String {
    let normalized = normal_form::nfkc(&decode_json_whitespace_escapes(text));
    if !normalized.contains('\n') {
        return mark_readable_bare_hex(&strip_control_chars(&normalized));
    }
    let mut builder = String::with_capacity(normalized.len());
    let mut previous = String::new();
    for (index, line) in normalized.split('\n').enumerate() {
        let line = strip_control_chars(line);
        if index > 0 && !wraps_base64_line(&previous, &line) {
            builder.push('\n');
        }
        builder.push_str(&line);
        previous = line;
    }
    mark_readable_bare_hex(&builder)
}
