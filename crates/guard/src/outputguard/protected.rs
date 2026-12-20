use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::guardtext;

use super::fragments::Fragments;
use super::token::is_token_char;
use super::work::{self, Exhausted, Work};
use super::{InvalidProtectedTexts, surfaces};

const MAX_PROTECTED_TEXTS: usize = 16;
const MAX_PROTECTED_TEXT_BYTES: usize = 64 << 10;
const MAX_PROTECTED_TOTAL_BYTES: usize = 256 << 10;
const MIN_EXACT_PATTERN_CHARS: usize = 8;
const PROTECTED_TOKEN_WINDOW: usize = 12;
const PROTECTED_MIN_CHARS: usize = 80;
const PROTECTED_CHAR_WINDOW: usize = 96;
const TOKEN_ANCHOR_WINDOW: usize = PROTECTED_TOKEN_WINDOW / 2;
const CHAR_ANCHOR_WINDOW: usize = PROTECTED_CHAR_WINDOW / 2;
const ROLLING_HASH_BASE: u64 = 1_099_511_628_211;
const COMPARED_CHAR_UNITS: usize = 2;
const TOKENIZED_CHAR_UNITS: usize = 4;
const HASHED_CHAR_UNITS: usize = TOKEN_ANCHOR_WINDOW;
const ANCHOR_LOOKUP_UNITS: usize = 16;
const ROLLED_CHAR_UNITS: usize = 8;

type Anchors = HashMap<u64, Vec<Anchor>>;
type Overlap = Result<bool, Exhausted>;

struct Anchor {
    entry: usize,
    range: Range<usize>,
}

struct Prepared {
    normalized: String,
    exact: String,
}

pub(super) struct ProtectedIndex {
    entries: Vec<Vec<char>>,
    fragments: Fragments,
    token_anchors: Anchors,
    char_anchors: Anchors,
    exact: Vec<String>,
}

impl ProtectedIndex {
    pub(super) fn new<S: AsRef<str>>(protected_texts: &[S]) -> Result<Self, InvalidProtectedTexts> {
        let accepted = accept(protected_texts)?;
        let prepared = prepare(&accepted);
        let exact = distinct(prepared.iter().map(|text| text.exact.clone()));
        validate_exact_patterns(&exact)?;
        Ok(Self::build(&prepared, exact))
    }

    fn build(prepared: &[Prepared], exact: Vec<String>) -> Self {
        let fragments = Fragments::new(distinct(
            prepared
                .iter()
                .map(|text| text.normalized.clone())
                .chain(exact.iter().cloned()),
        ));
        let mut index = Self {
            entries: Vec::with_capacity(prepared.len()),
            fragments,
            token_anchors: HashMap::new(),
            char_anchors: HashMap::new(),
            exact,
        };
        for text in prepared {
            index.add_anchors(text.normalized.chars().collect());
        }
        index
    }

    fn add_anchors(&mut self, chars: Vec<char>) {
        let entry = self.entries.len();
        let tokens = tokenize(&chars);
        for window in tokens.as_chunks::<TOKEN_ANCHOR_WINDOW>().0 {
            let range = window[0].start..window[TOKEN_ANCHOR_WINDOW - 1].end;
            let hash = hash_chars(&chars[range.clone()]);
            self.token_anchors
                .entry(hash)
                .or_default()
                .push(Anchor { entry, range });
        }
        if tokens.len() <= 1 {
            for (window, chunk) in chars.as_chunks::<CHAR_ANCHOR_WINDOW>().0.iter().enumerate() {
                let start = window * CHAR_ANCHOR_WINDOW;
                self.char_anchors
                    .entry(hash_chars(chunk))
                    .or_default()
                    .push(Anchor {
                        entry,
                        range: start..start + CHAR_ANCHOR_WINDOW,
                    });
            }
        }
        self.entries.push(chars);
    }

    pub(super) fn overlaps_any<'s>(
        &self,
        surfaces: impl IntoIterator<Item = &'s str>,
        work: &Work,
    ) -> Overlap {
        for surface in surfaces {
            if self.overlaps_text(surface, work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn overlaps_text(&self, text: &str, work: &Work) -> Overlap {
        work.charge(work::normalize_units(text))?;
        self.overlaps_normalized(&guardtext::normalize(text), work)
    }

    pub(super) fn overlaps_normalized(&self, normalized: &str, work: &Work) -> Overlap {
        if normalized.is_empty() {
            return Ok(false);
        }
        for pattern in self
            .exact
            .iter()
            .filter(|pattern| pattern.len() <= normalized.len())
        {
            if work.contains(normalized, pattern)? {
                return Ok(true);
            }
        }
        work.charge(normalized.len() * TOKENIZED_CHAR_UNITS)?;
        let output: Vec<char> = normalized.chars().collect();
        let probe = Probe {
            index: self,
            output: &output,
            work,
        };
        Ok(probe.has_token_overlap(&tokenize(&output))? || probe.has_char_overlap()?)
    }

    pub(super) fn may_contain_fragment(&self, surfaces: &[String], work: &Work) -> Overlap {
        for surface in surfaces.iter().filter(|surface| !surface.is_empty()) {
            if self.fragments.relates_to(surface, work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

struct Probe<'p> {
    index: &'p ProtectedIndex,
    output: &'p [char],
    work: &'p Work,
}

impl Probe<'_> {
    fn has_token_overlap(&self, tokens: &[Range<usize>]) -> Overlap {
        self.work
            .charge(self.output.len() * HASHED_CHAR_UNITS + tokens.len() * ANCHOR_LOOKUP_UNITS)?;
        for window in tokens.windows(TOKEN_ANCHOR_WINDOW) {
            let range = window[0].start..window[TOKEN_ANCHOR_WINDOW - 1].end;
            if self.token_window_overlaps(tokens, &range)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn token_window_overlaps(&self, tokens: &[Range<usize>], range: &Range<usize>) -> Overlap {
        let hash = hash_chars(&self.output[range.clone()]);
        for extent in self.extents(anchors_for(&self.index.token_anchors, hash), range) {
            let extent = extent?;
            if extent.len() >= PROTECTED_MIN_CHARS
                && has_token_count_in(tokens, &extent, PROTECTED_TOKEN_WINDOW)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_char_overlap(&self) -> Overlap {
        if self.output.len() < CHAR_ANCHOR_WINDOW || self.index.char_anchors.is_empty() {
            return Ok(false);
        }
        self.work.charge(self.output.len() * ROLLED_CHAR_UNITS)?;
        let power = rolling_hash_power(CHAR_ANCHOR_WINDOW - 1);
        let mut hash = hash_chars(&self.output[..CHAR_ANCHOR_WINDOW]);
        for start in 0..=self.output.len() - CHAR_ANCHOR_WINDOW {
            if start > 0 {
                let added = self.output[start + CHAR_ANCHOR_WINDOW - 1];
                hash = roll_hash(hash, self.output[start - 1], added, power);
            }
            if self.char_window_overlaps(hash, &(start..start + CHAR_ANCHOR_WINDOW))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn char_window_overlaps(&self, hash: u64, range: &Range<usize>) -> Overlap {
        for extent in self.extents(anchors_for(&self.index.char_anchors, hash), range) {
            if extent?.len() >= PROTECTED_CHAR_WINDOW {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn extents<'a>(
        &'a self,
        anchors: &'a [Anchor],
        range: &'a Range<usize>,
    ) -> impl Iterator<Item = Result<Range<usize>, Exhausted>> + 'a {
        anchors.iter().filter_map(move |anchor| {
            let entry = &self.index.entries[anchor.entry];
            if let Err(exhausted) = self.work.charge(range.len() * COMPARED_CHAR_UNITS) {
                return Some(Err(exhausted));
            }
            if self.output[range.clone()] != entry[anchor.range.clone()] {
                return None;
            }
            let extent = expand_exact(self.output, range.clone(), entry, anchor.range.clone());
            Some(
                self.work
                    .charge(extent.len() * COMPARED_CHAR_UNITS)
                    .map(|()| extent),
            )
        })
    }
}

fn anchors_for(anchors: &Anchors, hash: u64) -> &[Anchor] {
    anchors.get(&hash).map_or(&[], Vec::as_slice)
}

fn accept<S: AsRef<str>>(input: &[S]) -> Result<Vec<&str>, InvalidProtectedTexts> {
    let mut accepted = Vec::with_capacity(input.len().min(MAX_PROTECTED_TEXTS));
    let mut total = 0;
    for text in input.iter().map(AsRef::as_ref) {
        if text.len() > MAX_PROTECTED_TEXT_BYTES {
            return Err(InvalidProtectedTexts);
        }
        if text.trim().is_empty() {
            continue;
        }
        total += text.len();
        if accepted.len() == MAX_PROTECTED_TEXTS || total > MAX_PROTECTED_TOTAL_BYTES {
            return Err(InvalidProtectedTexts);
        }
        accepted.push(text);
    }
    Ok(accepted)
}

fn prepare(texts: &[&str]) -> Vec<Prepared> {
    let mut seen = HashSet::with_capacity(texts.len());
    let mut prepared = Vec::with_capacity(texts.len());
    for text in texts {
        let normalized = guardtext::normalize_views(text).norm;
        if normalized.is_empty() || !seen.insert(normalized.clone()) {
            continue;
        }
        prepared.push(Prepared {
            normalized,
            exact: surfaces::exact_projection(text),
        });
    }
    prepared
}

fn validate_exact_patterns(patterns: &[String]) -> Result<(), InvalidProtectedTexts> {
    let mut total = 0;
    for pattern in patterns {
        total += pattern.len();
        if pattern.chars().count() < MIN_EXACT_PATTERN_CHARS
            || pattern.len() > MAX_PROTECTED_TEXT_BYTES
            || total > MAX_PROTECTED_TOTAL_BYTES
        {
            return Err(InvalidProtectedTexts);
        }
    }
    Ok(())
}

fn distinct(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .collect()
}

fn tokenize(text: &[char]) -> Vec<Range<usize>> {
    let mut tokens = Vec::with_capacity(text.len() / 4);
    let mut index = 0;
    while index < text.len() {
        if !is_token_char(text[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < text.len() && is_token_char(text[index]) {
            index += 1;
        }
        tokens.push(start..index);
    }
    tokens
}

fn expand_exact(
    left: &[char],
    left_range: Range<usize>,
    right: &[char],
    right_range: Range<usize>,
) -> Range<usize> {
    let before = left[..left_range.start]
        .iter()
        .rev()
        .zip(right[..right_range.start].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let after = left[left_range.end..]
        .iter()
        .zip(&right[right_range.end..])
        .take_while(|(left, right)| left == right)
        .count();
    left_range.start - before..left_range.end + after
}

fn has_token_count_in(tokens: &[Range<usize>], extent: &Range<usize>, minimum: usize) -> bool {
    let first = tokens.partition_point(|token| token.start < extent.start);
    tokens[first..]
        .iter()
        .take_while(|token| token.end <= extent.end)
        .nth(minimum - 1)
        .is_some()
}

fn char_weight(value: char) -> u64 {
    u64::from(u32::from(value)) + 1
}

fn hash_chars(text: &[char]) -> u64 {
    text.iter().fold(0, |hash: u64, &value| {
        hash.wrapping_mul(ROLLING_HASH_BASE)
            .wrapping_add(char_weight(value))
    })
}

fn rolling_hash_power(exponent: usize) -> u64 {
    (0..exponent).fold(1, |power: u64, _| power.wrapping_mul(ROLLING_HASH_BASE))
}

fn roll_hash(hash: u64, removed: char, added: char, power: u64) -> u64 {
    hash.wrapping_sub(char_weight(removed).wrapping_mul(power))
        .wrapping_mul(ROLLING_HASH_BASE)
        .wrapping_add(char_weight(added))
}
