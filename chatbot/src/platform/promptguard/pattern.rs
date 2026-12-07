use std::ops::Range;

use regex_automata::meta::Regex;
use regex_automata::util::captures::Captures;
use regex_automata::{Input, Match};
use regex_syntax::hir::Hir;
use thiserror::Error;

mod class;
mod factor;
mod literals;
mod names;
mod node;
mod stack;
mod translate;

#[cfg(test)]
mod tests;

pub use literals::{
    best_literal_group, literal_branches, literal_groups, max_match_chars, normalize_literal_groups,
};
pub use node::Node;

use crate::platform::errorchain::Chain;

const NEST_LIMIT: u32 = 1000;
const NFA_SIZE_LIMIT: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PatternError {
    #[error("error parsing regexp: {0}")]
    Syntax(String),
    #[error("pattern uses {0}, which cannot be matched with its Go regexp meaning")]
    Unsupported(String),
    #[error("pattern cannot be compiled: {0}")]
    Build(String),
}

#[derive(Debug)]
pub struct Pattern {
    source: String,
    regex: Regex,
    hir: Hir,
    root: Node,
}

pub struct FoundMatch {
    pub whole: Range<usize>,
    pub group: Option<Range<usize>>,
}

impl Pattern {
    pub fn new(pattern: &str) -> Result<Self, PatternError> {
        let parsed = translate::parse(pattern)?;
        let hir = regex_syntax::ParserBuilder::new()
            .utf8(false)
            .octal(true)
            .nest_limit(NEST_LIMIT)
            .build()
            .parse(&parsed.canonical)
            .map_err(|error| PatternError::Build(Chain(&error).to_string()))?;
        let regex = Regex::builder()
            .configure(Regex::config().nfa_size_limit(Some(NFA_SIZE_LIMIT)))
            .build_from_hir(&hir)
            .map_err(|error| PatternError::Build(Chain(&error).to_string()))?;
        Ok(Self {
            source: pattern.to_owned(),
            regex,
            hir,
            root: parsed.root,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.source
    }

    pub const fn hir(&self) -> &Hir {
        &self.hir
    }

    pub const fn root(&self) -> &Node {
        &self.root
    }

    pub fn has_groups(&self) -> bool {
        self.regex.captures_len() > 1
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        self.regex.find(text).map(|found| found.range())
    }

    pub fn find_all(&self, text: &str, limit: usize) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        leftmost_matches(
            text,
            limit,
            |position| {
                let input = Input::new(text).range(position..);
                self.regex
                    .search(&input)
                    .map(|matched| found_at(&matched, None))
            },
            &mut found,
        );
        found.into_iter().map(|matched| matched.whole).collect()
    }

    pub fn find_all_groups(&self, text: &str) -> Vec<FoundMatch> {
        let mut captures: Captures = self.regex.create_captures();
        let mut found = Vec::new();
        leftmost_matches(
            text,
            usize::MAX,
            |position| {
                let input = Input::new(text).range(position..);
                self.regex.search_captures(&input, &mut captures);
                let group = captures.get_group(1).map(|span| span.range());
                captures
                    .get_match()
                    .map(|matched| found_at(&matched, group))
            },
            &mut found,
        );
        found
    }
}

fn found_at(matched: &Match, group: Option<Range<usize>>) -> FoundMatch {
    FoundMatch {
        whole: matched.range(),
        group,
    }
}

fn leftmost_matches(
    text: &str,
    limit: usize,
    mut search: impl FnMut(usize) -> Option<FoundMatch>,
    found: &mut Vec<FoundMatch>,
) {
    let mut position = 0;
    let mut previous_end = None;
    while found.len() < limit && position <= text.len() {
        let Some(matched) = search(position) else {
            break;
        };
        let (start, end) = (matched.whole.start, matched.whole.end);
        let accept = !(end == position && previous_end == Some(start));
        position = if end == position {
            position + text[position..].chars().next().map_or(1, char::len_utf8)
        } else {
            end
        };
        previous_end = Some(end);
        if accept {
            found.push(matched);
        }
    }
}
