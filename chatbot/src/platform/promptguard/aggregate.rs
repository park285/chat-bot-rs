use std::cell::RefCell;
use std::rc::Rc;

use crate::platform::guardtext::{Views, normalize, normalize_views};

use super::automaton::LiteralAutomaton;
use super::policy::{KindSet, SegmentKind, View};
use super::rulepack::CompiledRule;
use super::segments::{
    BOUNDARY_WINDOW_CHARS, GUARD_BOUNDARY_MARKER, Piece, SegmentLiterals, TailChunk, TextSegment,
    first_chars, last_chars, walk_text_segments,
};

#[derive(Debug, Default)]
struct RollingView {
    data: String,
    chars: usize,
}

impl RollingView {
    fn initialize(&mut self, text: &str) {
        let chars = text.chars().count();
        if chars > BOUNDARY_WINDOW_CHARS {
            last_chars(text, BOUNDARY_WINDOW_CHARS).clone_into(&mut self.data);
            self.chars = BOUNDARY_WINDOW_CHARS;
        } else {
            text.clone_into(&mut self.data);
            self.chars = chars;
        }
    }

    fn with_suffix(&self, separator: &str, right: &str) -> String {
        let right = first_chars(right, BOUNDARY_WINDOW_CHARS);
        let mut text = String::with_capacity(self.data.len() + separator.len() + right.len());
        text.push_str(&self.data);
        text.push_str(separator);
        text.push_str(right);
        text
    }

    fn advance(&mut self, separator: &str, next: &str) -> (usize, usize) {
        let next_chars = next.chars().count();
        let added = separator.chars().count() + next_chars;
        let trimmed = (self.chars + added).saturating_sub(BOUNDARY_WINDOW_CHARS);
        if next_chars >= BOUNDARY_WINDOW_CHARS {
            last_chars(next, BOUNDARY_WINDOW_CHARS).clone_into(&mut self.data);
            self.chars = BOUNDARY_WINDOW_CHARS;
            return (added, trimmed);
        }
        self.data.push_str(separator);
        self.data.push_str(next);
        if trimmed > 0 {
            let start = self
                .data
                .char_indices()
                .nth(trimmed)
                .map_or(self.data.len(), |(index, _)| index);
            self.data.drain(..start);
        }
        self.chars = BOUNDARY_WINDOW_CHARS.min(self.chars + added);
        (added, trimmed)
    }
}

#[derive(Debug, Default)]
pub struct AggregateTail {
    raw: RollingView,
    norm: RollingView,
    joined: RollingView,
    chunks: Vec<TailChunk>,
    window_raw_norm: Option<String>,
}

impl AggregateTail {
    fn initialize(&mut self, segment: &TextSegment) {
        self.raw.initialize(&segment.views.raw);
        self.norm.initialize(&segment.views.norm);
        self.joined.initialize(&segment.views.joined);
        self.chunks.push(TailChunk {
            kind: segment.kind,
            raw_chars: self.raw.chars,
            norm_chars: self.norm.chars,
            joined_chars: self.joined.chars,
            piece: segment.piece.clone(),
        });
    }

    fn normalized_raw_window(&mut self, raw: &str) -> String {
        self.window_raw_norm
            .get_or_insert_with(|| normalize(raw))
            .clone()
    }

    fn aggregate_with(&mut self, right: &TextSegment) -> TextSegment {
        let raw = self.raw.with_suffix("", &right.views.raw);
        let raw_norm = self.normalized_raw_window(&raw);
        let norm = self
            .norm
            .with_suffix(GUARD_BOUNDARY_MARKER, &right.views.norm);
        let joined = self.joined.with_suffix("", &right.views.joined);
        let kinds = self
            .chunks
            .iter()
            .fold(KindSet::default(), |kinds, chunk| kinds.with(chunk.kind))
            .with(right.kind);
        TextSegment {
            kind: SegmentKind::Plain,
            kinds,
            aggregate: true,
            views: Rc::new(Views { raw, norm, joined }),
            raw_norm,
            raw_chunks: self.chunks.clone(),
            piece: right.piece.clone(),
            literals: Some(Rc::new(RefCell::new(SegmentLiterals::default()))),
        }
    }

    fn advance(&mut self, segment: &TextSegment) {
        self.window_raw_norm = None;
        let (raw_added, raw_trimmed) = self.raw.advance("", &segment.views.raw);
        let (norm_added, norm_trimmed) = self
            .norm
            .advance(GUARD_BOUNDARY_MARKER, &segment.views.norm);
        let (joined_added, joined_trimmed) = self.joined.advance("", &segment.views.joined);
        self.chunks.push(TailChunk {
            kind: segment.kind,
            raw_chars: raw_added,
            norm_chars: norm_added,
            joined_chars: joined_added,
            piece: segment.piece.clone(),
        });
        trim_chunks(&mut self.chunks, raw_trimmed, |chunk| &mut chunk.raw_chars);
        trim_chunks(&mut self.chunks, norm_trimmed, |chunk| {
            &mut chunk.norm_chars
        });
        trim_chunks(&mut self.chunks, joined_trimmed, |chunk| {
            &mut chunk.joined_chars
        });
        self.chunks.retain(|chunk| {
            chunk.raw_chars != 0 || chunk.norm_chars != 0 || chunk.joined_chars != 0
        });
    }
}

fn trim_chunks(
    chunks: &mut [TailChunk],
    mut trim: usize,
    select: impl Fn(&mut TailChunk) -> &mut usize,
) {
    for chunk in chunks {
        if trim == 0 {
            return;
        }
        let value = select(chunk);
        let removed = (*value).min(trim);
        *value -= removed;
        trim -= removed;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Raw,
    Aggregate,
}

pub type SegmentVisitor<'v> = &'v mut dyn FnMut(Phase, &TextSegment);

struct EvaluationWalk<'w> {
    prefilter: &'w AggregatePrefilter,
    visit: SegmentVisitor<'w>,
    tail: AggregateTail,
    first: Option<TextSegment>,
    initialized: bool,
}

impl EvaluationWalk<'_> {
    fn segment(&mut self, mut segment: TextSegment) {
        let piece = Rc::new(Piece::new(Rc::clone(&segment.views)));
        segment.literals = Some(Rc::clone(&piece.literals));
        segment.piece = Some(piece);
        (self.visit)(Phase::Raw, &segment);
        if !self.initialized {
            let Some(first) = self.first.take() else {
                self.first = Some(segment);
                return;
            };
            self.tail.initialize(&first);
            self.initialized = true;
        }
        if self.prefilter.may_match(&mut self.tail, &segment) {
            (self.visit)(Phase::Aggregate, &self.tail.aggregate_with(&segment));
        }
        self.tail.advance(&segment);
    }
}

pub fn walk_evaluation_parts(
    parts: &[&str],
    prefilter: &AggregatePrefilter,
    visit: SegmentVisitor<'_>,
) {
    let mut walk = EvaluationWalk {
        prefilter,
        visit,
        tail: AggregateTail::default(),
        first: None,
        initialized: false,
    };
    for part in parts {
        walk_text_segments(part, &mut |segment| walk.segment(segment));
    }
}

#[derive(Debug, Default)]
struct ViewPrefilter {
    automaton: Option<LiteralAutomaton>,
    has_rules: bool,
    unfiltered: bool,
}

impl ViewPrefilter {
    fn new(mut literals: Vec<String>, unfiltered: bool) -> Self {
        literals.sort();
        literals.dedup();
        if literals.is_empty() {
            return Self {
                automaton: None,
                has_rules: unfiltered,
                unfiltered,
            };
        }
        match LiteralAutomaton::new(&literals) {
            Some(automaton) => Self {
                automaton: Some(automaton),
                has_rules: true,
                unfiltered,
            },
            None => Self {
                automaton: None,
                has_rules: true,
                unfiltered: true,
            },
        }
    }

    fn matches(&self, text: &[u8]) -> bool {
        self.automaton
            .as_ref()
            .is_some_and(|automaton| automaton.matches(text))
    }
}

#[derive(Debug, Default)]
pub struct AggregatePrefilter {
    raw_norm: ViewPrefilter,
    norm: ViewPrefilter,
    joined: ViewPrefilter,
}

#[derive(Default)]
struct Collected {
    literals: Vec<String>,
    unfiltered: bool,
}

impl Collected {
    fn add_rule(&mut self, rule: &CompiledRule) {
        if rule.aggregate_prefilter.is_empty() {
            self.unfiltered = true;
            return;
        }
        for literal in &rule.aggregate_prefilter {
            let value = if rule.view == View::AggregateJoined {
                normalize_views(literal).joined
            } else {
                literal.clone()
            };
            if value.is_empty() {
                self.unfiltered = true;
            } else {
                self.literals.push(value);
            }
        }
    }
}

impl AggregatePrefilter {
    pub fn compile(rules: &[CompiledRule]) -> Self {
        let mut collected: [Collected; 3] = Default::default();
        for rule in rules {
            let slot = match rule.view {
                View::Raw => 0,
                View::AggregateNorm => 1,
                View::AggregateJoined => 2,
                View::Norm | View::Joined => continue,
            };
            collected[slot].add_rule(rule);
        }
        let [raw_norm, norm, joined] =
            collected.map(|entry| ViewPrefilter::new(entry.literals, entry.unfiltered));
        Self {
            raw_norm,
            norm,
            joined,
        }
    }

    fn may_match(&self, tail: &mut AggregateTail, right: &TextSegment) -> bool {
        if self.raw_norm.has_rules && self.raw_norm_may_match(tail, right) {
            return true;
        }
        if self.norm.has_rules {
            let mut buffer = tail.norm.data.clone();
            buffer.push_str(GUARD_BOUNDARY_MARKER);
            buffer.push_str(first_chars(&right.views.norm, BOUNDARY_WINDOW_CHARS));
            if self.norm.unfiltered || self.norm.matches(buffer.as_bytes()) {
                return true;
            }
        }
        if self.joined.has_rules {
            let mut buffer = tail.joined.data.clone();
            buffer.push_str(first_chars(&right.views.joined, BOUNDARY_WINDOW_CHARS));
            return self.joined.unfiltered || self.joined.matches(buffer.as_bytes());
        }
        false
    }

    fn raw_norm_may_match(&self, tail: &mut AggregateTail, right: &TextSegment) -> bool {
        if self.raw_norm.unfiltered {
            return true;
        }
        let mut raw = tail.raw.data.clone();
        raw.push_str(first_chars(&right.views.raw, BOUNDARY_WINDOW_CHARS));
        let Some(automaton) = self.raw_norm.automaton.as_ref() else {
            return false;
        };
        if let Some(matched) = automaton.matches_normalized_ascii(raw.as_bytes()) {
            return matched;
        }
        automaton.matches(tail.normalized_raw_window(&raw).as_bytes())
    }
}
