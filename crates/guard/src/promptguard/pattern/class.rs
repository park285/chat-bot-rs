use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, HirKind};

use super::PatternError;

use chatbot_platform::errorchain::Chain;

pub const MAX_CHAR: u32 = 0x10_FFFF;
pub const MIN_FOLD: u32 = 0x41;
pub const MAX_FOLD: u32 = 0x1_E943;
const SURROGATE_FIRST: u32 = 0xD800;
const SURROGATE_LAST: u32 = 0xDFFF;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharSet(Vec<(u32, u32)>);

impl CharSet {
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    pub fn from_ranges(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        Self(merged)
    }

    fn from_class(class: &ClassUnicode) -> Self {
        let mut ranges: Vec<(u32, u32)> = class
            .iter()
            .map(|range| (u32::from(range.start()), u32::from(range.end())))
            .collect();
        let spans_gap =
            |set: &Self| set.contains(SURROGATE_FIRST - 1) && set.contains(SURROGATE_LAST + 1);
        if spans_gap(&Self(ranges.clone())) {
            ranges.push((SURROGATE_FIRST, SURROGATE_LAST));
        }
        Self::from_ranges(ranges)
    }

    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.0
    }

    pub fn union(&self, other: &Self) -> Self {
        Self::from_ranges(self.0.iter().chain(&other.0).copied().collect())
    }

    pub fn folded(&self) -> Self {
        let window: Vec<(u32, u32)> = self
            .0
            .iter()
            .map(|&(lo, hi)| (lo.max(MIN_FOLD), hi.min(MAX_FOLD)))
            .filter(|&(lo, hi)| {
                let closed = lo == MIN_FOLD && hi == MAX_FOLD;
                lo <= hi && !closed
            })
            .collect();
        if window.is_empty() {
            return self.clone();
        }
        let mut class = Self(window).to_class();
        class.case_fold_simple();
        self.union(&Self::from_class(&class))
    }

    pub fn negated(&self) -> Self {
        let mut class = self.to_class();
        class.negate();
        Self::from_class(&class)
    }

    pub fn render(&self) -> String {
        let class = self.to_class();
        if class.ranges().is_empty() {
            return "(?-i:[^\\x{0}-\\x{10FFFF}])".to_owned();
        }
        let ranges: String = class
            .iter()
            .map(|range| {
                let (start, end) = (u32::from(range.start()), u32::from(range.end()));
                if start == end {
                    format!("\\x{{{start:X}}}")
                } else {
                    format!("\\x{{{start:X}}}-\\x{{{end:X}}}")
                }
            })
            .collect();
        format!("(?-i:[{ranges}])")
    }

    pub fn contains(&self, code_point: u32) -> bool {
        self.0
            .iter()
            .any(|&(lo, hi)| lo <= code_point && code_point <= hi)
    }

    pub fn single_char(&self) -> Option<u32> {
        match self.0.as_slice() {
            [(lo, hi)] if lo == hi => Some(*lo),
            _ => None,
        }
    }

    pub fn fold_pair(&self) -> Option<u32> {
        let (first, second) = match self.0.as_slice() {
            [(a, b), (c, d)] if a == b && c == d => (*a, *c),
            [(a, b)] if a.checked_add(1) == Some(*b) => (*a, *b),
            _ => return None,
        };
        let pair = simple_fold(first) == second && simple_fold(second) == first;
        pair.then_some(first)
    }

    pub fn is_full(&self) -> bool {
        self.0 == [(0, MAX_CHAR)]
    }

    pub fn is_all_but_newline(&self) -> bool {
        self.0 == [(0, 9), (11, MAX_CHAR)]
    }

    fn to_class(&self) -> ClassUnicode {
        let surrogate = SURROGATE_FIRST..=SURROGATE_LAST;
        let mut spans: Vec<(u32, u32)> = Vec::with_capacity(self.0.len());
        for &(lo, hi) in &self.0 {
            let lo = if surrogate.contains(&lo) {
                SURROGATE_LAST + 1
            } else {
                lo
            };
            let hi = if surrogate.contains(&hi) {
                SURROGATE_FIRST - 1
            } else {
                hi.min(MAX_CHAR)
            };
            match spans.last_mut() {
                _ if lo > hi => {}
                Some(last) if last.1 == SURROGATE_FIRST - 1 && lo == SURROGATE_LAST + 1 => {
                    last.1 = hi;
                }
                _ => spans.push((lo, hi)),
            }
        }
        ClassUnicode::new(spans.into_iter().filter_map(|(lo, hi)| {
            Some(ClassUnicodeRange::new(
                char::from_u32(lo)?,
                char::from_u32(hi)?,
            ))
        }))
    }
}

pub fn class_set(text: &str) -> Result<CharSet, PatternError> {
    let hir = regex_syntax::ParserBuilder::new()
        .build()
        .parse(text)
        .map_err(|error| {
            PatternError::Unsupported(format!("class {text}: {error}", error = Chain(&error)))
        })?;
    match hir.kind() {
        HirKind::Class(Class::Unicode(class)) => Ok(CharSet::from_class(class)),
        HirKind::Class(Class::Bytes(class)) if class.ranges().is_empty() => Ok(CharSet::empty()),
        HirKind::Literal(literal) => literal_set(&literal.0),
        _ => Err(PatternError::Unsupported(format!("class {text}"))),
    }
}

fn literal_set(bytes: &[u8]) -> Result<CharSet, PatternError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| PatternError::Unsupported("a non-UTF-8 class".to_owned()))?;
    let chars = text
        .chars()
        .map(|code_point| (u32::from(code_point), u32::from(code_point)))
        .collect();
    Ok(CharSet::from_ranges(chars))
}

fn orbit(value: char) -> Vec<char> {
    let mut class = ClassUnicode::new([ClassUnicodeRange::new(value, value)]);
    class.case_fold_simple();
    class
        .iter()
        .flat_map(|range| range.start()..=range.end())
        .collect()
}

pub fn min_fold(value: char) -> char {
    orbit(value).into_iter().min().unwrap_or(value)
}

fn simple_fold(code_point: u32) -> u32 {
    let Some(value) = char::from_u32(code_point) else {
        return code_point;
    };
    let members = orbit(value);
    members
        .iter()
        .copied()
        .find(|&member| member > value)
        .or_else(|| members.first().copied())
        .map_or(code_point, u32::from)
}
