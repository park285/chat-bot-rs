#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::NumBuffer;
use std::iter::Peekable;
use std::ops::Range;
use std::sync::LazyLock;

use chatbot_platform::plaintext;
use chatbot_platform::weburl::{self, Authority};
use chatbot_provider::websearch::MAX_SOURCES;
use regex::Regex;
use url::Url;

use super::Source;

const MAX_SOURCE_LABEL_CHARS: usize = 40;
const OPEN_URL: &str = "(https://";
const LABEL_TRIM: &str = " -\u{2013}\u{2014}\u{b7}:()";

static PLAIN_CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?-u:\b)(?:www\.)?[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?\([\t\n\f\r ]*https://[^)\t\n\f\r ]+[\t\n\f\r ]*\)",
    )
    .expect("plain citation pattern compiles")
});
static INLINE_HTTP_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)https?://[^\t\n\f\r ]+").expect("inline URL pattern compiles")
});

pub(super) struct CompactSources<'a> {
    pub(super) labels: Vec<Cow<'a, str>>,
    indices: Vec<(&'a str, usize)>,
}

pub(super) fn compact_sources<'a>(sources: &'a [Source], body: &str) -> CompactSources<'a> {
    let has_links = body.contains("://");
    let mut labels: Vec<Cow<'_, str>> = Vec::with_capacity(sources.len());
    let mut indices = Vec::with_capacity(if has_links { sources.len() } else { 0 });
    let mut seen = (sources.len() > MAX_SOURCES).then(|| HashMap::with_capacity(sources.len()));
    for source in sources {
        let url = source.url.trim();
        if url.is_empty() {
            continue;
        }
        let (label, lowercase) = format_source_label(source, seen.is_some());
        if label.is_empty() {
            continue;
        }
        let index = if let Some(seen) = &mut seen {
            let key = lowercase.map_or_else(|| Cow::Owned(plaintext::lower(&label)), Cow::Borrowed);
            *seen.entry(key).or_insert_with(|| {
                labels.push(label);
                labels.len()
            })
        } else if let Some(index) = labels.iter().position(|known| same_label(known, &label)) {
            index + 1
        } else {
            labels.push(label);
            labels.len()
        };
        if has_links || !url.starts_with("https://") && !url.contains("://") {
            indices.push((url, index));
        }
    }
    indices.sort_by_key(|&(url, _)| url_key(url));
    indices.dedup_by_key(|(url, _)| *url);
    CompactSources { labels, indices }
}

const fn url_key(url: &str) -> (Reverse<usize>, &str) {
    (Reverse(url.len()), url)
}

fn label_lowercase(c: char) -> char {
    match c {
        '\0'..='\x7f' => c.to_ascii_lowercase(),
        '가'..='힣' => c,
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn same_label(left: &str, right: &str) -> bool {
    let mut right = right.chars();
    left.chars().all(|a| {
        right
            .next()
            .is_some_and(|b| a == b || label_lowercase(a) == label_lowercase(b))
    }) && right.next().is_none()
}

impl CompactSources<'_> {
    pub(super) fn citation_links<'a>(&self, body: &'a str) -> Cow<'a, str> {
        if self.indices.is_empty() {
            return Cow::Borrowed(body);
        }
        let mut body = Cow::Borrowed(body);
        if body.contains('(') && body.contains("://") {
            if let Some(replaced) = self.replace_citations(&body, markdown_citations(&body)) {
                body = Cow::Owned(replaced);
            }
            if let Some(replaced) = self.replace_citations(&body, plain_citations(&body)) {
                body = Cow::Owned(replaced);
            }
        }
        if !body.contains("://")
            && self
                .indices
                .iter()
                .all(|(url, _)| url.starts_with("https://") || url.contains("://"))
        {
            return body;
        }
        if replace_disjoint_urls(&mut body, &self.indices) {
            return body;
        }
        let mut scratch = String::new();
        for &(url, index) in &self.indices {
            let mut copied = 0;
            for (start, matched) in body.match_indices(url) {
                if copied == 0 {
                    scratch.reserve(body.len());
                }
                scratch.push_str(&body[copied..start]);
                push_marker(&mut scratch, index);
                copied = start + matched.len();
            }
            if copied == 0 {
                continue;
            }
            scratch.push_str(&body[copied..]);
            if let Cow::Owned(previous) = &mut body {
                std::mem::swap(previous, &mut scratch);
                scratch.clear();
            } else {
                body = Cow::Owned(std::mem::take(&mut scratch));
            }
        }
        body
    }

    fn replace_citations<'a>(
        &self,
        body: &str,
        citations: impl Iterator<Item = (Range<usize>, &'a str)>,
    ) -> Option<String> {
        let mut output = String::new();
        let mut copied = 0;
        for (range, url) in citations {
            let key = url_key(url.trim());
            let Ok(position) = self
                .indices
                .binary_search_by_key(&key, |&(url, _)| url_key(url))
            else {
                continue;
            };
            let index = self.indices[position].1;
            if copied == 0 {
                output.reserve(body.len());
            }
            output.push_str(&body[copied..range.start]);
            push_marker(&mut output, index);
            copied = range.end;
        }
        if copied == 0 {
            return None;
        }
        output.push_str(&body[copied..]);
        Some(output)
    }
}

fn url_delimiter(body: &str, path: usize) -> Option<usize> {
    body[path..]
        .bytes()
        .position(|b| matches!(b, b')' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
        .map(|offset| path + offset)
}

fn markdown_citations(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    let mut cursor = 0;
    let mut delimiter = 0;
    std::iter::from_fn(move || {
        loop {
            let start = cursor + body[cursor..].find('[')?;
            let label = start + 1;
            let close = label + body[label..].find(']')?;
            cursor = close + 1;
            if close == label || !body[cursor..].starts_with(OPEN_URL) {
                continue;
            }
            let path = cursor + OPEN_URL.len();
            if delimiter < path {
                delimiter = url_delimiter(body, path)?;
            }
            if delimiter == path || body.as_bytes()[delimiter] != b')' {
                continue;
            }
            let url = &body[cursor + 1..delimiter];
            cursor = delimiter + 1;
            return Some((start..cursor, url));
        }
    })
}

fn plain_citations(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    let mut cursor = 0;
    let mut matches = None;
    std::iter::from_fn(move || {
        if matches.is_none() {
            let open = cursor + body[cursor..].find('(')?;
            if let Some((range, url)) = ascii_citation(body, open) {
                cursor = range.end;
                return Some((range, url));
            }
        }
        matches
            .get_or_insert_with(|| PLAIN_CITATION.find_iter(&body[cursor..]))
            .find_map(|found| {
                let mut citation = found.as_str();
                if !citation.as_bytes()[0].is_ascii() {
                    citation = PLAIN_CITATION.find(citation)?.as_str();
                }
                let (_, tail) = citation.split_once('(')?;
                Some((
                    cursor + found.start()..cursor + found.end(),
                    tail.trim_suffix(")"),
                ))
            })
    })
}

fn ascii_citation(body: &str, open: usize) -> Option<(Range<usize>, &str)> {
    if !body[open..].starts_with(OPEN_URL) {
        return None;
    }
    let bytes = body.as_bytes();
    let host = bytes[..open]
        .iter()
        .rposition(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'.' | b'-'))
        .map_or(0, |end| end + 1);
    if !(1..=253).contains(&(open - host))
        || !bytes[host].is_ascii_alphanumeric()
        || !bytes[open - 1].is_ascii_alphanumeric()
        || host > 0 && (!bytes[host - 1].is_ascii() || bytes[host - 1] == b'_')
    {
        return None;
    }
    let path = open + OPEN_URL.len();
    let end = url_delimiter(body, path)?;
    if end == path || bytes[end] != b')' {
        return None;
    }
    Some((host..end + 1, &body[open + 1..end]))
}

fn replace_disjoint_urls(body: &mut Cow<'_, str>, urls: &[(&str, usize)]) -> bool {
    const PREFIX: &str = "https://";
    if urls.len() < 2
        || !urls
            .iter()
            .all(|(url, _)| url.starts_with(PREFIX) && !url.contains('[') && !url.contains(']'))
    {
        return false;
    }
    let mut output = String::new();
    let mut copied = 0;
    for (start, _) in body.match_indices('h') {
        if !body[start..].starts_with(PREFIX) {
            continue;
        }
        if start < copied {
            return false;
        }
        let suffix = &body.as_bytes()[start..];
        let Some(&(url, index)) = urls.iter().find(|(url, _)| {
            suffix.get(url.len() - 1) == url.as_bytes().last() && suffix.starts_with(url.as_bytes())
        }) else {
            continue;
        };
        if copied == 0 {
            output.reserve(body.len());
        }
        output.push_str(&body[copied..start]);
        push_marker(&mut output, index);
        copied = start + url.len();
    }
    if copied != 0 {
        output.push_str(&body[copied..]);
        *body = Cow::Owned(output);
    }
    true
}

fn push_marker(output: &mut String, index: usize) {
    output.push('[');
    output.push_str(index.format_into(&mut NumBuffer::new()));
    output.push(']');
}

fn clean_label_prefix(title: &str, mut lowercase: bool) -> Option<(&str, &str, bool)> {
    let mut space = false;
    let mut chars = title.chars();
    for c in chars.by_ref().take(MAX_SOURCE_LABEL_CHARS) {
        if c <= '\u{3000}' && (needs_escape(c) || c.is_whitespace() && (space || c != ' ')) {
            return None;
        }
        space = c == ' ';
        lowercase = lowercase && label_lowercase(c) == c;
    }
    let (head, tail) = title.split_at(title.len() - chars.as_str().len());
    Some((head, tail, lowercase))
}

fn clipped_label(prefix: &str) -> String {
    let prefix = prefix.trim_end();
    let mut label = String::with_capacity(prefix.len() + '…'.len_utf8());
    label.push_str(prefix);
    label.push('…');
    label
}

fn fixed_label(title: &str) -> Option<String> {
    const PREFIX_BYTES: usize = (MAX_SOURCE_LABEL_CHARS + 1) * 4;
    const SCHEME_BYTES: usize = "https".len() * 4 + "://".len();
    if title.len() <= PREFIX_BYTES + SCHEME_BYTES
        || title.starts_with(|c| LABEL_TRIM.contains(c))
        || title[..title.floor_char_boundary(PREFIX_BYTES + SCHEME_BYTES)].contains("://")
    {
        return None;
    }
    let prefix = &title[..title.floor_char_boundary(PREFIX_BYTES)];
    if let Some((head, tail, _)) = clean_label_prefix(prefix, false) {
        return tail
            .chars()
            .any(|c| !c.is_whitespace() && !LABEL_TRIM.contains(c))
            .then(|| clipped_label(head));
    }
    let mut chars = fields(prefix).peekable();
    let label = label_text(&mut chars, title.len());
    chars.any(|c| !LABEL_TRIM.contains(c)).then_some(label)
}

fn format_source_label(source: &Source, need_key: bool) -> (Cow<'_, str>, Option<&str>) {
    let title = source.title.trim();
    if let Some(label) = fixed_label(title) {
        return (Cow::Owned(label), None);
    }
    if !title.contains("://") {
        let label = match clean_label_prefix(title, need_key) {
            Some((head, "", lowercase)) => return (Cow::Borrowed(head), lowercase.then_some(head)),
            Some((head, _, _)) => clipped_label(head),
            None => label_text(&mut fields(title).peekable(), title.len()),
        };
        return (Cow::Owned(label), None);
    }
    let mut title: String = fields(&source.title).collect();
    if looks_like_http_url(&title) {
        let host = first_host(&title, &source.url);
        if !host.is_empty() {
            title = host;
        }
    } else if let Cow::Owned(stripped) = INLINE_HTTP_URL.replace_all(&title, " ") {
        let stripped: String = fields(&stripped).collect();
        stripped
            .trim_matches(|character| LABEL_TRIM.contains(character))
            .clone_into(&mut title);
        if title.is_empty() {
            title = first_host(&source.title, &source.url);
        }
    }
    let label = label_text(&mut title.chars().peekable(), title.len());
    (Cow::Owned(fields(&label).collect()), None)
}

const fn needs_escape(character: char) -> bool {
    matches!(character, '\\' | '[' | ']' | '|')
}

fn label_text(chars: &mut Peekable<impl Iterator<Item = char>>, bytes: usize) -> String {
    let mut escaped = String::with_capacity(bytes.min(MAX_SOURCE_LABEL_CHARS * 4 + '…'.len_utf8()));
    for character in chars.by_ref().take(MAX_SOURCE_LABEL_CHARS) {
        if needs_escape(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    if chars.peek().is_some() {
        escaped.truncate(escaped.trim_end().len());
        escaped.push('\u{2026}');
    }
    escaped
}

fn fields(value: &str) -> impl Iterator<Item = char> {
    let mut space = true;
    value.trim_end().chars().filter_map(move |character| {
        if character.is_whitespace() {
            let repeated = space;
            space = true;
            (!repeated).then_some(' ')
        } else {
            space = false;
            Some(character)
        }
    })
}

fn looks_like_http_url(value: &str) -> bool {
    let value = value.trim().as_bytes();
    [b"https://".as_slice(), b"http://"].iter().any(|prefix| {
        value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix)
    })
}

fn first_host(primary: &str, secondary: &str) -> String {
    let host = source_hostname(primary);
    if host.is_empty() {
        source_hostname(secondary)
    } else {
        host
    }
}

fn source_hostname(raw: &str) -> String {
    let trimmed = raw.trim();
    if !displayable(trimmed) {
        return String::new();
    }
    let typed = Authority::of(trimmed).map_or("", |authority| authority.host);
    let Some(shown) = displayed_host(typed) else {
        return String::new();
    };
    let host = plaintext::lower(&shown);
    let host = host.trim();
    let host = host.strip_suffix('.').unwrap_or(host);
    host.trim_prefix("www.").to_owned()
}

fn displayable(trimmed: &str) -> bool {
    let reference = trimmed
        .split_once('#')
        .map_or(trimmed, |(reference, _)| reference);
    let authority = trimmed
        .split_once("//")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    !reference.contains(|character: char| character.is_ascii_control())
        && !authority.contains(['\\', ' '])
        && Url::parse(trimmed).is_ok_and(|url| weburl::components_decodable(&url))
}

fn displayed_host(typed: &str) -> Option<String> {
    if typed.chars().all(label_host_char) {
        weburl::decoded_host(typed)
    } else {
        None
    }
}

fn label_host_char(character: char) -> bool {
    !character.is_ascii()
        || character.is_ascii_alphanumeric()
        || "-._~!$&'()*+,;=:[]<>\"%".contains(character)
}
