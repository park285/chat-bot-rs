use std::ops::Range;

use regex_automata::Input;
use regex_automata::meta::Regex;
use regex_automata::util::captures::Captures;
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

use chatbot_platform::errorchain::Chain;

const NEST_LIMIT: u32 = 1000;
const NFA_SIZE_LIMIT: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PatternError {
    #[error("invalid regular expression: {0}")]
    Syntax(String),
    #[error("unsupported regular expression construct: {0}")]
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

    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        self.regex.find(text).map(|found| found.range())
    }

    pub fn find_all(&self, text: &str) -> impl Iterator<Item = Range<usize>> {
        self.ranges(text, None)
    }

    pub fn exclusion_ranges(&self, text: &str) -> impl Iterator<Item = Range<usize>> {
        let captures = (self.regex.captures_len() > 1).then(|| self.regex.create_captures());
        self.ranges(text, captures)
    }

    fn ranges(
        &self,
        text: &str,
        mut captures: Option<Captures>,
    ) -> impl Iterator<Item = Range<usize>> {
        let mut position = 0;
        let mut previous_end = None;
        std::iter::from_fn(move || {
            while position <= text.len() {
                let input = Input::new(text).range(position..);
                let matched = if let Some(groups) = &mut captures {
                    self.regex.search_captures(&input, groups);
                    groups.get_match()?
                } else {
                    self.regex.search(&input)?
                };
                let end = matched.end();
                let adjacent_empty = end == position && previous_end == Some(matched.start());
                position = if end == position {
                    position + text[position..].chars().next().map_or(1, char::len_utf8)
                } else {
                    end
                };
                previous_end = Some(end);
                if adjacent_empty {
                    continue;
                }
                let Some(groups) = &captures else {
                    return Some(matched.range());
                };
                if let Some(group) = groups.get_group(1) {
                    return Some(group.range());
                }
            }
            None
        })
    }
}
