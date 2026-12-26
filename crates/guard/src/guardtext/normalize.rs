use std::borrow::Cow;
use std::sync::LazyLock;

use super::base64::is_base64_char;
use super::escapes::{is_bare_hex_line, mark_readable_bare_hex};
use super::unicode17::{self, Category, is_hangul_syllable, is_hangul_triplet};
use super::{confusables, jamo, normal_form};

const JOIN_MAX_RUN: usize = 4;
const COMPAT_JAMO_FIRST: char = '\u{3130}';
const COMPAT_JAMO_LAST: char = '\u{318f}';
const COMPAT_JAMO_PREFIX: u8 = {
    let first = COMPAT_JAMO_FIRST.encode_utf8(&mut [0; 4]).as_bytes()[0];
    assert!(first == COMPAT_JAMO_LAST.encode_utf8(&mut [0; 4]).as_bytes()[0]);
    first
};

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
                let mut bytes = [0; 4];
                normalize_unicode(value.encode_utf8(&mut bytes), true)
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
    if text.is_ascii() {
        let (norm, joined) = normalize_ascii::<true>(text, true);
        return Views {
            raw: text.to_owned(),
            norm,
            joined,
        };
    }
    let raw = compose_jamo_sequences(text).into_owned();
    let norm = normalize_with_hangul(&raw, true);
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
        normalize_ascii::<false>(text, trim_edges).0
    } else {
        normalize_with_hangul(text, trim_edges)
    }
}

fn normalize_ascii<const JOIN: bool>(text: &str, trim_edges: bool) -> (String, String) {
    let replacements = &*ASCII_REPLACEMENT;
    let mut normalized = Vec::with_capacity(text.len());
    let mut joined = Vec::with_capacity(if JOIN { text.len() } else { 0 });
    let mut space = trim_edges;
    let mut separators = 0;
    let mut push = |byte: u8| {
        if JOIN && ASCII_JOIN[usize::from(byte)] == JoinClass::Word {
            normalized.push(byte);
            if separators > JOIN_MAX_RUN && !joined.is_empty() {
                joined.push(b' ');
            }
            joined.push(byte);
            separators = 0;
            space = false;
        } else if byte != b' ' || !space {
            space = byte == b' ';
            normalized.push(byte);
            separators += 1;
        }
    };
    let mut previous = 0;
    for index in 0..text.len() {
        previous = folded_byte(text.as_bytes(), index, previous);
        match replacements[usize::from(previous)].as_bytes() {
            &[byte] => push(byte),
            other => other.iter().copied().for_each(&mut push),
        }
    }
    if trim_edges && space {
        normalized.pop();
    }
    (
        String::from_utf8(normalized).expect("ASCII replacements are complete UTF-8 strings"),
        String::from_utf8(joined).expect("joined ASCII is valid UTF-8"),
    )
}

fn hangul_prefix(bytes: &[u8]) -> usize {
    let triples = bytes.as_chunks::<3>().0;
    let mut blocks = triples.as_chunks::<8>().0.iter().peekable();
    let mut end = 0;
    while let Some(block) = blocks.next()
        && block.iter().copied().all(is_hangul_triplet)
    {
        end += block.as_flattened().len();
        while blocks.next_if_eq(&block).is_some() {
            end += block.as_flattened().len();
        }
    }
    end
}

fn normalize_with_hangul(text: &str, trim_edges: bool) -> String {
    let bytes = text.as_bytes();
    let mut index = hangul_prefix(bytes);
    let replacements = &*ASCII_REPLACEMENT;
    let mut normalized = String::new();
    let mut copied = 0;
    let mut space = trim_edges && index == 0;
    let mut previous = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if !byte.is_ascii() {
            if !bytes[index..]
                .first_chunk()
                .is_some_and(|&part| is_hangul_triplet(part))
            {
                drop(normalized);
                return normalize_unicode(text, trim_edges);
            }
            previous = 0;
            space = false;
            index += 3;
            continue;
        }
        previous = folded_byte(bytes, index, previous);
        let replacement = &replacements[usize::from(previous)];
        index += 1;
        let replacement = match replacement.as_bytes() {
            [] => "",
            b" " if space => "",
            &[same] if same == byte => {
                space = same == b' ';
                continue;
            }
            _ => {
                space = replacement == " ";
                replacement.as_str()
            }
        };
        if copied == 0 {
            normalized.reserve(text.len());
        }
        normalized.push_str(&text[copied..index - 1]);
        normalized.push_str(replacement);
        copied = index;
    }
    normalized.push_str(&text[copied..]);
    if trim_edges && space {
        normalized.pop();
    }
    normalized
}

fn folded_byte(bytes: &[u8], index: usize, previous: u8) -> u8 {
    let value = bytes[index];
    if value == b'I'
        && previous.is_ascii_lowercase()
        && !matches!(bytes.get(index + 1), Some(b'n' | b'g'))
    {
        b'l'
    } else {
        value
    }
}

fn fold_disguised_capital_i(text: &str) -> Cow<'_, str> {
    if !text.contains('I') {
        return Cow::Borrowed(text);
    }
    let mut folded = Cow::Borrowed(text);
    let mut previous = 0;
    for index in 0..text.len() {
        previous = folded_byte(text.as_bytes(), index, previous);
        if previous == b'l' && text.as_bytes()[index] == b'I' {
            folded.to_mut().replace_range(index..=index, "l");
        }
    }
    folded
}

const fn is_compat_jamo(value: char) -> bool {
    matches!(value, COMPAT_JAMO_FIRST..=COMPAT_JAMO_LAST)
}

fn can_skip_non_korean(run: &str) -> bool {
    let fast = &*ASCII_FAST_PATH;
    run.bytes()
        .all(|value| fast.get(usize::from(value)).copied().unwrap_or(false))
}

fn push_confusable_slice(push: &mut impl FnMut(char), slice: &str) {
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
        push(if value == '\u{28d}' { 'm' } else { value });
    }
}

fn push_non_korean(push: &mut impl FnMut(char), buffer: &str) {
    if buffer.is_empty() {
        return;
    }
    let run = fold_disguised_capital_i(buffer);
    if can_skip_non_korean(&run) {
        run.chars().for_each(push);
        return;
    }
    let mut start = 0;
    for (index, byte) in run.bytes().enumerate() {
        if matches!(byte, b'm' | b'M') {
            push_confusable_slice(push, &run[start..index]);
            push(char::from(byte));
            start = index + 1;
        }
    }
    push_confusable_slice(push, &run[start..]);
}

pub(super) fn normalize_unicode(text: &str, trim_edges: bool) -> String {
    let text = normal_form::nfkc(text);
    let mut builder = String::with_capacity(text.len());
    let mut last_space = trim_edges;
    let mut push = |value| match unicode17::category(value) {
        Category::Control | Category::Format => {}
        Category::Separator => {
            if !last_space {
                builder.push(' ');
                last_space = true;
            }
        }
        _ => {
            builder.push(unicode17::to_lower(value));
            last_space = false;
        }
    };
    let mut start = 0;
    for (index, value) in text.char_indices() {
        if is_hangul_syllable(value) || is_compat_jamo(value) {
            push_non_korean(&mut push, &text[start..index]);
            push(value);
            start = index + value.len_utf8();
        }
    }
    push_non_korean(&mut push, &text[start..]);
    if trim_edges && last_space {
        builder.pop();
    }
    builder
}

pub(super) fn trim_space(text: &str) -> &str {
    text.trim_matches(unicode17::is_space)
}

pub(super) fn strip_control_chars(text: &str) -> Cow<'_, str> {
    let first = if text.is_ascii() {
        text.as_bytes().iter().position(u8::is_ascii_control)
    } else {
        text.find(unicode17::is_control_or_format)
    };
    let Some(start) = first else {
        return Cow::Borrowed(text);
    };
    let mut stripped = String::with_capacity(text.len());
    stripped.push_str(&text[..start]);
    stripped.extend(
        text[start..]
            .chars()
            .filter(|&value| !unicode17::is_control_or_format(value)),
    );
    Cow::Owned(stripped)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum JoinClass {
    Word,
    Separator,
    Other,
}

const ASCII_JOIN: [JoinClass; 128] = {
    let mut classes = [JoinClass::Other; 128];
    let mut byte = 0u8;
    while byte < 128 {
        if byte.is_ascii_alphanumeric() {
            classes[byte as usize] = JoinClass::Word;
        } else if byte.is_ascii_punctuation() || unicode17::is_space(byte as char) {
            classes[byte as usize] = JoinClass::Separator;
        }
        byte += 1;
    }
    classes
};

fn join_class(value: char) -> JoinClass {
    if value.is_ascii() {
        return ASCII_JOIN[value as usize];
    }
    match unicode17::category(value) {
        Category::Letter | Category::Number | Category::NonspacingMark | Category::OtherMark => {
            JoinClass::Word
        }
        Category::Separator | Category::Punctuation | Category::Symbol => JoinClass::Separator,
        _ if unicode17::is_space(value) => JoinClass::Separator,
        _ => JoinClass::Other,
    }
}

pub(super) fn is_join_separator(value: char) -> bool {
    join_class(value) == JoinClass::Separator
}

pub fn is_wordish(value: char) -> bool {
    join_class(value) == JoinClass::Word
}

pub fn join_short_separators(text: &str, max_run: usize) -> String {
    if !text.is_ascii() {
        return join_chars(text, max_run);
    }
    let mut joined = Vec::with_capacity(text.len());
    let mut previous_word = false;
    let mut separators = 0;
    for byte in text.bytes() {
        let class = ASCII_JOIN[usize::from(byte)];
        if class == JoinClass::Separator {
            separators += 1;
            continue;
        }
        let word = class == JoinClass::Word;
        if separators > 0 && !joined.is_empty() && (separators > max_run || !previous_word || !word)
        {
            joined.push(b' ');
        }
        joined.push(byte);
        previous_word = word;
        separators = 0;
    }
    String::from_utf8(joined).expect("joined ASCII is valid UTF-8")
}

fn join_chars(text: &str, max_run: usize) -> String {
    let mut joined = String::with_capacity(text.len());
    let mut start = 0;
    let mut index = 0;
    let mut previous_word = false;
    let mut separators = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        let byte = bytes[index];
        let (class, width) = if byte.is_ascii() {
            (ASCII_JOIN[usize::from(byte)], 1)
        } else if bytes[index..]
            .first_chunk()
            .is_some_and(|&part| is_hangul_triplet(part))
        {
            (JoinClass::Word, 3)
        } else {
            let value = text[index..]
                .chars()
                .next()
                .expect("nonempty character suffix");
            (join_class(value), value.len_utf8())
        };
        if class == JoinClass::Separator {
            if separators == 0 {
                joined.push_str(&text[start..index]);
            }
            separators += 1;
        } else {
            let word = class == JoinClass::Word;
            if separators > 0 {
                if !joined.is_empty() && (separators > max_run || !previous_word || !word) {
                    joined.push(' ');
                }
                start = index;
                separators = 0;
            }
            previous_word = word;
        }
        index += width;
    }
    if separators == 0 {
        joined.push_str(&text[start..]);
    }
    joined
}

pub fn compose_jamo_sequences(text: &str) -> Cow<'_, str> {
    if text.is_ascii() || !text.as_bytes().contains(&COMPAT_JAMO_PREFIX) {
        return Cow::Borrowed(text);
    }
    let Some(first) = text.find(is_compat_jamo) else {
        return Cow::Borrowed(text);
    };
    let mut result = String::with_capacity(text.len());
    result.push_str(&text[..first]);
    let mut jamos: Vec<char> = Vec::new();
    for value in text[first..].chars() {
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
    let decoded = decode_json_whitespace_escapes(text);
    let normalized = normal_form::nfkc(&decoded);
    if !normalized.contains('\n') {
        return mark_readable_bare_hex(&strip_control_chars(&normalized));
    }
    let mut builder = String::with_capacity(normalized.len());
    let mut previous = Cow::Borrowed("");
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
