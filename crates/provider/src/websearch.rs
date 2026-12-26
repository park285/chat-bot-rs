pub mod anthropicmessages;
mod source;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::error::Error;
use std::future::Future;
use std::pin::Pin;

use thiserror::Error as DeriveError;

use chatbot_platform::plaintext;
use tokio::time::Instant;

use crate::ai::Citation;

pub use source::valid_source_url;

pub const MAX_SOURCES: usize = 4;
pub const MAX_SOURCE_URL_BYTES: usize = 2048;
pub const MAX_SOURCE_TITLE_BYTES: usize = 256;

const FALLBACK_TITLE: &str = "Source";
const LAST_TITLE_SEPARATOR: char = '\u{3000}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroundingStatus {
    Succeeded,
    NoSearch,
    Failed,
}

impl GroundingStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::NoSearch => "no_search",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grounding {
    pub brief: String,
    pub sources: Vec<Citation>,
    pub search_requests: i64,
}

impl Grounding {
    pub fn searched(&self) -> bool {
        self.search_requests > 0 && !self.brief.trim().is_empty()
    }

    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            brief: self.brief.trim().to_owned(),
            sources: normalize_sources(&self.sources),
            search_requests: self.search_requests.max(0),
        }
    }
}

#[derive(Debug, DeriveError)]
#[error("ground web search")]
pub struct GroundingError {
    #[source]
    pub source: Box<dyn Error + Send + Sync>,
}

pub type GroundingFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Grounding, GroundingError>> + Send + 'a>>;

pub trait Grounder: Send + Sync {
    fn ground<'a>(&'a self, query: &'a str, deadline: Instant) -> GroundingFuture<'a>;
}

pub fn normalize_sources(sources: &[Citation]) -> Vec<Citation> {
    let mut normalized: Vec<Citation> = Vec::with_capacity(sources.len().min(MAX_SOURCES));
    let mut untitled = [false; MAX_SOURCES];
    let mut keys = (sources.len() > 1).then(<[Cow<'_, str>; MAX_SOURCES]>::default);
    for source in sources {
        if normalized.len() == MAX_SOURCES && !untitled.contains(&true) {
            break;
        }
        let url = source.url.trim();
        let Some(hostname) = source::public_hostname(url) else {
            continue;
        };
        if let Some(keys) = &mut keys {
            let key = if url.is_ascii() {
                Cow::Borrowed(url)
            } else {
                Cow::Owned(plaintext::lower(url))
            };
            if let Some(index) = keys[..normalized.len()]
                .iter()
                .position(|known| known.eq_ignore_ascii_case(&key))
            {
                if untitled[index]
                    && let Some(title) = clean_title(&source.title)
                    && !title.is_empty()
                {
                    normalized[index].title = title;
                    untitled[index] = false;
                }
                continue;
            }
            if normalized.len() == MAX_SOURCES {
                continue;
            }
            keys[normalized.len()] = key;
        }
        let title = clean_title(&source.title);
        untitled[normalized.len()] = title.as_deref() == Some("");
        normalized.push(Citation {
            title: match title {
                Some(title) if !title.is_empty() => title,
                _ if source::fragment_unescapes(url) => fallback_title(hostname),
                _ => FALLBACK_TITLE.to_owned(),
            },
            url: url.to_owned(),
        });
    }
    normalized
}

fn fallback_title(hostname: &str) -> String {
    let host = match hostname.split_once('.') {
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("www") => rest,
        _ => hostname,
    };
    host.to_ascii_lowercase()
}

fn clean_title(raw: &str) -> Option<String> {
    let mut rest = raw.trim_start_matches(is_title_separator);
    let mut title = String::new();
    while !rest.is_empty() {
        let room =
            MAX_SOURCE_TITLE_BYTES.checked_sub(title.len() + usize::from(!title.is_empty()))?;
        let limit = rest.ceil_char_boundary(room + 1);
        let end = title_span_end(&rest[..limit]);
        if end > room {
            return None;
        }
        if title.is_empty() {
            if end == rest.len() {
                return Some(rest.to_owned());
            }
            title.reserve(rest.len().min(MAX_SOURCE_TITLE_BYTES));
        } else {
            title.push(' ');
        }
        title.push_str(&rest[..end]);
        rest = rest[end..].trim_start_matches(is_title_separator);
    }
    Some(title)
}

fn title_span_end(text: &str) -> usize {
    const LAST_LEAD: u8 = LAST_TITLE_SEPARATOR.encode_utf8(&mut [0; 4]).as_bytes()[0];
    const BLOCK: usize = 16;
    let mut prefix = 0;
    for block in text.as_bytes().as_chunks::<BLOCK>().0 {
        let candidates = block.map(|byte| matches!(byte, 0..=b' ' | 0x7f | 0xc0..=LAST_LEAD));
        if candidates != [false; BLOCK] {
            break;
        }
        prefix += block.len();
    }
    let start = text.ceil_char_boundary(prefix);
    let mut chars = text[start..].char_indices();
    while let Some((index, separator)) = chars.find(|&(_, value)| is_title_separator(value)) {
        if separator != ' '
            || chars
                .next()
                .is_none_or(|(_, next)| is_title_separator(next))
        {
            return start + index;
        }
    }
    text.len()
}

const fn is_title_separator(letter: char) -> bool {
    letter <= LAST_TITLE_SEPARATOR
        && (letter.is_whitespace() || letter.is_control() || plaintext::is_bidi_control(letter))
}
