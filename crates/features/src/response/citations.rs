#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use chatbot_platform::plaintext;
use chatbot_platform::weburl::{self, Authority};
use regex::{Captures, Regex};
use url::Url;

use super::Source;

const MAX_SOURCE_LABEL_CHARS: usize = 40;
const LABEL_TRIM: &str = " -\u{2013}\u{2014}\u{b7}:()";

static MARKDOWN_CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[([^\]]+)\]\((https://[^)\t\n\f\r ]+)\)")
        .expect("markdown citation pattern compiles")
});
static PLAIN_CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?-u:\b)(?:www\.)?[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?\([\t\n\f\r ]*(https://[^)\t\n\f\r ]+)[\t\n\f\r ]*\)",
    )
    .expect("plain citation pattern compiles")
});
static INLINE_HTTP_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)https?://[^\t\n\f\r ]+").expect("inline URL pattern compiles")
});

pub(super) struct CompactSources<'a> {
    pub(super) labels: Vec<String>,
    indices: HashMap<&'a str, usize>,
}

pub(super) fn compact_sources(sources: &[Source]) -> CompactSources<'_> {
    let mut labels = Vec::new();
    let mut indices = HashMap::new();
    let mut seen = HashMap::new();
    for source in sources {
        let url = source.url.trim();
        let label = format_source_label(source);
        if label.is_empty() || url.is_empty() {
            continue;
        }
        let index = *seen.entry(plaintext::lower(&label)).or_insert_with(|| {
            labels.push(label);
            labels.len()
        });
        indices.entry(url).or_insert(index);
    }
    CompactSources { labels, indices }
}

impl CompactSources<'_> {
    pub(super) fn citation_links<'a>(&self, body: &'a str) -> Cow<'a, str> {
        if self.indices.is_empty() || body.trim().is_empty() {
            return Cow::Borrowed(body);
        }
        let mut body = Cow::Borrowed(body);
        for (pattern, group) in [(&*MARKDOWN_CITATION, 2), (&*PLAIN_CITATION, 1)] {
            if let Cow::Owned(replaced) = replace_citations(&body, pattern, group, &self.indices) {
                body = Cow::Owned(replaced);
            }
        }
        let mut urls: Vec<_> = self.indices.iter().collect();
        urls.sort_unstable_by(|(left, _), (right, _)| {
            right.len().cmp(&left.len()).then_with(|| left.cmp(right))
        });
        for (url, index) in urls {
            if body.contains(*url) {
                body = Cow::Owned(body.replace(*url, &format!("[{index}]")));
            }
        }
        body
    }
}

fn replace_citations<'a>(
    body: &'a str,
    pattern: &Regex,
    group: usize,
    indices: &HashMap<&str, usize>,
) -> Cow<'a, str> {
    pattern.replace_all(body, |captures: &Captures<'_>| {
        let matched = captures.get(0).map_or("", |found| found.as_str());
        pattern
            .captures(matched)
            .and_then(|isolated| isolated.get(group))
            .and_then(|url| indices.get(url.as_str().trim()))
            .map_or_else(|| matched.to_owned(), |index| format!("[{index}]"))
    })
}

fn format_source_label(source: &Source) -> String {
    let mut title = fields(&source.title);
    if title.is_empty() {
        return title;
    }
    if looks_like_http_url(&title) {
        let host = first_host(&title, &source.url);
        if !host.is_empty() {
            title = host;
        }
    } else if INLINE_HTTP_URL.is_match(&title) {
        let stripped = fields(&INLINE_HTTP_URL.replace_all(&title, " "));
        stripped
            .trim_matches(|character| LABEL_TRIM.contains(character))
            .clone_into(&mut title);
        if title.is_empty() {
            title = first_host(&source.title, &source.url);
        }
    }
    if title.chars().count() > MAX_SOURCE_LABEL_CHARS {
        let head: String = title.chars().take(MAX_SOURCE_LABEL_CHARS).collect();
        title = format!("{}\u{2026}", head.trim());
    }
    markdown_link_text(&title)
}

fn fields(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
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
    host.strip_prefix("www.").unwrap_or(host).to_owned()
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

pub(super) fn markdown_link_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in fields(value).chars() {
        if matches!(character, '\\' | '[' | ']' | '|') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}
