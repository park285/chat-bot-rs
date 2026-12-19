mod address;
pub mod anthropicmessages;
mod source;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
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
const WWW_PREFIX: &str = "www.";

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
    pub search_requests: i64,
    #[source]
    pub source: Box<dyn Error + Send + Sync>,
}

pub type GroundingFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Grounding, GroundingError>> + Send + 'a>>;

pub trait Grounder: Send + Sync {
    fn ground<'a>(&'a self, query: &'a str, deadline: Instant) -> GroundingFuture<'a>;
}

pub fn normalize_sources(sources: &[Citation]) -> Vec<Citation> {
    let mut normalized: Vec<Citation> = Vec::with_capacity(MAX_SOURCES);
    let mut untitled = Vec::with_capacity(MAX_SOURCES);
    let mut index_by_key: HashMap<String, usize> = HashMap::with_capacity(MAX_SOURCES);
    for source in sources {
        let url = source.url.trim();
        let Some(hostname) = source::public_hostname(url) else {
            continue;
        };
        let title = clean_title(&source.title);
        let displayable = displayable(&title);
        if let Some(&index) = index_by_key.get(&plaintext::lower(url)) {
            if untitled[index] && displayable {
                normalized[index].title = title;
                untitled[index] = false;
            }
            continue;
        }
        if normalized.len() == MAX_SOURCES {
            continue;
        }
        untitled.push(title.is_empty());
        index_by_key.insert(plaintext::lower(url), normalized.len());
        normalized.push(Citation {
            title: if displayable {
                title
            } else if source::fragment_unescapes(url) {
                fallback_title(&hostname)
            } else {
                FALLBACK_TITLE.to_owned()
            },
            url: url.to_owned(),
        });
    }
    normalized
}

fn fallback_title(hostname: &str) -> String {
    if hostname.trim().is_empty() {
        return FALLBACK_TITLE.to_owned();
    }
    let lowered = plaintext::lower(hostname);
    if let Some(rest) = lowered.strip_prefix(WWW_PREFIX) {
        return rest.to_owned();
    }
    lowered
}

fn clean_title(raw: &str) -> String {
    raw.split(is_title_separator)
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

const fn displayable(title: &str) -> bool {
    !title.is_empty() && title.len() <= MAX_SOURCE_TITLE_BYTES
}

const fn is_title_separator(letter: char) -> bool {
    letter.is_whitespace()
        || letter.is_control()
        || matches!(
            letter,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}
