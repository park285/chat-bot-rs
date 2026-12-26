use std::rc::Rc;

use crate::guardtext::{Views, normalize, normalize_views};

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
    raw_window: Option<(String, String)>,
    norm_clear: bool,
    joined_clear: bool,
}

impl AggregateTail {
    fn initialize(&mut self, kind: SegmentKind, piece: Rc<Piece>) {
        self.raw.initialize(&piece.views.raw);
        self.norm.initialize(&piece.views.norm);
        self.joined.initialize(&piece.views.joined);
        self.chunks.push(TailChunk {
            kind,
            raw_chars: self.raw.chars,
            norm_chars: self.norm.chars,
            joined_chars: self.joined.chars,
            piece: Some(piece),
        });
    }

    fn aggregate_with(&mut self, right: &TextSegment) -> TextSegment {
        let (raw, raw_norm) = self.raw_window.take().unwrap_or_else(|| {
            let raw = self.raw.with_suffix("", &right.views.raw);
            let normalized = normalize(&raw);
            (raw, normalized)
        });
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
            literals: SegmentLiterals::default(),
        }
    }

    fn advance(&mut self, kind: SegmentKind, piece: Rc<Piece>) {
        if self.chunks.is_empty() {
            self.initialize(kind, piece);
            return;
        }
        self.raw_window = None;
        let (raw_added, raw_trimmed) = self.raw.advance("", &piece.views.raw);
        let (norm_added, norm_trimmed) =
            self.norm.advance(GUARD_BOUNDARY_MARKER, &piece.views.norm);
        let (joined_added, joined_trimmed) = self.joined.advance("", &piece.views.joined);
        self.chunks.push(TailChunk {
            kind,
            raw_chars: raw_added,
            norm_chars: norm_added,
            joined_chars: joined_added,
            piece: Some(piece),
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

struct RecentWindow {
    views: Rc<Views>,
    raw_norm: String,
    raw_match: bool,
    literals: SegmentLiterals,
}

struct EvaluationWalk<'w> {
    prefilter: &'w AggregatePrefilter,
    visit: SegmentVisitor<'w>,
    tail: AggregateTail,
    previous: Option<(SegmentKind, Rc<Piece>)>,
    recent: [Option<RecentWindow>; SegmentKind::ALL.len()],
}

impl EvaluationWalk<'_> {
    fn segment(&mut self, mut segment: TextSegment) {
        let piece = Rc::new(Piece::new(Rc::clone(&segment.views)));
        segment.piece = Some(Rc::clone(&piece));
        (self.visit)(Phase::Raw, &segment);
        let Some((kind, previous)) = self.previous.replace((segment.kind, piece)) else {
            return;
        };
        self.tail.advance(kind, previous);
        let recent = &mut self.recent[segment.kind.index()];
        let mut previous = recent.take();
        let raw_match =
            self.prefilter
                .raw_norm_may_match(&mut self.tail, &segment, previous.as_mut());
        if !self
            .prefilter
            .may_match(&mut self.tail, &segment, raw_match)
        {
            return;
        }
        let mut aggregate = self.tail.aggregate_with(&segment);
        if let Some(mut window) = previous {
            window
                .literals
                .retain_matching(&window.views, &aggregate.views);
            aggregate.literals = window.literals;
        }
        (self.visit)(Phase::Aggregate, &aggregate);
        *recent = Some(RecentWindow {
            views: aggregate.views,
            raw_norm: aggregate.raw_norm,
            raw_match,
            literals: aggregate.literals,
        });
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
        previous: None,
        recent: Default::default(),
    };
    for part in parts {
        walk_text_segments(part, &mut |segment| walk.segment(segment));
    }
}

#[derive(Debug, Default)]
enum ViewPrefilter {
    #[default]
    Disabled,
    Unfiltered,
    Filtered(LiteralAutomaton),
}

impl ViewPrefilter {
    fn new(mut literals: Vec<String>, unfiltered: bool) -> Self {
        if unfiltered {
            return Self::Unfiltered;
        }
        if literals.is_empty() {
            return Self::Disabled;
        }
        literals.sort();
        literals.dedup();
        LiteralAutomaton::new(&literals).map_or(Self::Unfiltered, Self::Filtered)
    }

    fn may_match(&self, left: &str, separator: &str, right: &str, clear: &mut bool) -> bool {
        match self {
            Self::Disabled => false,
            Self::Unfiltered => true,
            Self::Filtered(automaton) => {
                let start = if *clear {
                    left.floor_char_boundary(left.len().saturating_sub(automaton.overlap_bytes))
                } else {
                    0
                };
                let prefix = first_chars(right, BOUNDARY_WINDOW_CHARS);
                let matched = automaton.matches(&[&left[start..], separator, prefix]);
                *clear = !matched && prefix.len() == right.len();
                matched
            }
        }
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

    fn may_match(&self, tail: &mut AggregateTail, right: &TextSegment, raw_match: bool) -> bool {
        if raw_match {
            tail.norm_clear = false;
            tail.joined_clear = false;
            return true;
        }
        if self.norm.may_match(
            &tail.norm.data,
            GUARD_BOUNDARY_MARKER,
            &right.views.norm,
            &mut tail.norm_clear,
        ) {
            tail.joined_clear = false;
            return true;
        }
        self.joined.may_match(
            &tail.joined.data,
            "",
            &right.views.joined,
            &mut tail.joined_clear,
        )
    }

    fn raw_norm_may_match(
        &self,
        tail: &mut AggregateTail,
        right: &TextSegment,
        previous: Option<&mut RecentWindow>,
    ) -> bool {
        let automaton = match &self.raw_norm {
            ViewPrefilter::Disabled => return false,
            ViewPrefilter::Unfiltered => return true,
            ViewPrefilter::Filtered(automaton) => automaton,
        };
        let suffix = first_chars(&right.views.raw, BOUNDARY_WINDOW_CHARS);
        let bytes = tail.raw.data.bytes().chain(suffix.bytes());
        if let Some(matched) = automaton.matches_normalized_ascii(bytes) {
            return matched;
        }
        let raw = [tail.raw.data.as_str(), suffix].concat();
        if let Some(window) = previous
            && raw == window.views.raw
        {
            tail.raw_window = Some((raw, std::mem::take(&mut window.raw_norm)));
            return window.raw_match;
        }
        let normalized = normalize(&raw);
        let matched = automaton.matches(&[&normalized]);
        tail.raw_window = Some((raw, normalized));
        matched
    }
}
