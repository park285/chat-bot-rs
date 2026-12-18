use std::rc::Rc;
use std::sync::LazyLock;

use crate::guardtext::{Views, is_letter, is_number, normalize_view, normalize_views};

use super::pattern::Pattern;
use super::policy::{CompiledPolicy, SegmentKind, View};
use super::rulepack::{CompiledRule, MatchMode, RequiredLiteralFilter, RuleType, branches_pass};
use super::segments::{
    GUARD_BOUNDARY_MARKER, LiteralSlot, MaskedViews, Piece, TailChunk, TextSegment,
};
use super::types::Match;

const RULE_EXCLUSION_MASK: char = '\u{E101}';
const MAX_SPAN_BYTES: usize = 120;

static SENTENCE_BOUNDARY: LazyLock<Option<Pattern>> = LazyLock::new(|| {
    Pattern::new("[^\\s.!?。．！？]\\s+[^\\s.!?。．！？]+([.!?。．！？]\\s+)").ok()
});

#[derive(Clone, Copy)]
pub struct MatchContext<'g> {
    pub policy: &'g CompiledPolicy,
    pub filter: Option<&'g RequiredLiteralFilter>,
}

#[derive(Clone, Copy)]
struct Input<'t> {
    text: &'t str,
    weight: f64,
}

struct MaskSpan {
    start: usize,
    end: usize,
    chars: Option<usize>,
}

fn exclusion_spans(exclusion: &Pattern, raw: &str) -> Vec<MaskSpan> {
    let has_groups = exclusion.has_groups();
    exclusion
        .find_all_groups(raw)
        .into_iter()
        .filter_map(|found| {
            if has_groups {
                found.group
            } else {
                Some(found.whole)
            }
        })
        .map(|range| MaskSpan {
            start: range.start,
            end: range.end,
            chars: None,
        })
        .collect()
}

pub fn segment_view(views: &Views, view: View) -> &str {
    match view {
        View::Raw => &views.raw,
        View::Joined | View::AggregateJoined => &views.joined,
        View::Norm | View::AggregateNorm => &views.norm,
    }
}

impl CompiledRule {
    fn applies_to(&self, segment: &TextSegment) -> bool {
        if !segment.aggregate {
            return self.segments.contains(segment.kind);
        }
        SegmentKind::ALL
            .into_iter()
            .any(|kind| segment.kinds.contains(kind) && self.segments.contains(kind))
    }

    pub fn match_segment(
        &self,
        segment: &TextSegment,
        cx: MatchContext<'_>,
        limit: usize,
    ) -> Vec<Match> {
        if !self.masks_text() {
            return self.match_segment_text(segment, cx, limit);
        }
        if segment.aggregate {
            return self.match_aggregate_excluding(segment, cx, limit);
        }
        let matches = self.match_segment_text(segment, cx, limit);
        if matches.is_empty() {
            return matches;
        }
        let (views, changed) = match &segment.piece {
            Some(piece) => self.masked_piece_views(piece),
            None => self.mask_views(&segment.views),
        };
        if !changed {
            return matches;
        }
        self.match_segment_text(
            &TextSegment {
                views,
                ..TextSegment::new(segment.kind, Views::default())
            },
            cx,
            limit,
        )
    }

    fn mask_views(&self, views: &Rc<Views>) -> (Rc<Views>, bool) {
        match self.mask_exclusions(&views.raw) {
            Some(masked) => (Rc::new(normalize_views(&masked)), true),
            None => (Rc::clone(views), false),
        }
    }

    pub fn masked_piece_views(&self, piece: &Piece) -> (Rc<Views>, bool) {
        if let Some(cached) = piece
            .masked
            .borrow()
            .iter()
            .find(|cached| cached.key == self.mask_key)
        {
            return (Rc::clone(&cached.views), cached.changed);
        }
        let masked = self.mask_exclusions(&piece.views.raw);
        let changed = masked.is_some();
        let masked = masked.unwrap_or_else(|| piece.views.raw.clone());
        let views = if changed {
            piece
                .masked
                .borrow()
                .iter()
                .find(|cached| cached.changed && cached.masked == masked)
                .map_or_else(
                    || Rc::new(normalize_views(&masked)),
                    |cached| Rc::clone(&cached.views),
                )
        } else {
            Rc::clone(&piece.views)
        };
        piece.masked.borrow_mut().push(MaskedViews {
            key: self.mask_key.clone(),
            masked,
            views: Rc::clone(&views),
            changed,
        });
        (views, changed)
    }

    fn mask_spans(&self, raw: &str) -> Vec<MaskSpan> {
        let mut spans = Vec::new();
        for (exclusion, groups) in self.exclude.iter().zip(&self.exclude_literal_groups) {
            if contains_all_literal_groups_ascii_fold(raw, groups) {
                spans.extend(exclusion_spans(exclusion, raw));
            }
        }
        if self.sentence_break > 0
            && let Some(pattern) = SENTENCE_BOUNDARY.as_ref()
        {
            let chars = Some(self.sentence_break);
            spans.extend(
                pattern
                    .find_all_groups(raw)
                    .into_iter()
                    .filter_map(|found| found.group)
                    .map(|group| MaskSpan {
                        start: group.start,
                        end: group.end,
                        chars,
                    }),
            );
        }
        spans
    }

    pub fn mask_exclusions(&self, raw: &str) -> Option<String> {
        let mut spans = self.mask_spans(raw);
        if spans.is_empty() {
            return None;
        }
        spans.sort_by_key(|span| span.start);
        let mut masked = String::with_capacity(raw.len());
        let mut position = 0;
        for span in spans {
            if span.end <= position {
                continue;
            }
            let start = span.start.max(position);
            masked.push_str(&raw[position..start]);
            let chars = span
                .chars
                .unwrap_or_else(|| raw[start..span.end].chars().count());
            masked.extend(std::iter::repeat_n(RULE_EXCLUSION_MASK, chars));
            position = span.end;
        }
        masked.push_str(&raw[position..]);
        Some(masked)
    }

    fn match_aggregate_excluding(
        &self,
        segment: &TextSegment,
        cx: MatchContext<'_>,
        limit: usize,
    ) -> Vec<Match> {
        let matches = self.crossing_matches(segment, cx, limit);
        if matches.is_empty() {
            return matches;
        }
        let Some(piece) = segment.piece.as_ref() else {
            return matches;
        };
        let (right, right_changed) = self.masked_piece_views(piece);
        let (left, left_changed) = self.masked_aggregate_left(&segment.raw_chunks);
        if !left_changed && !right_changed {
            return matches;
        }
        let left_chars = left.chars().count();
        let mut views = Views::default();
        let mut chunk = TailChunk {
            kind: SegmentKind::Plain,
            raw_chars: 0,
            norm_chars: 0,
            joined_chars: 0,
            piece: None,
        };
        if self.view == View::AggregateNorm {
            views.norm = format!("{left}{GUARD_BOUNDARY_MARKER}{}", right.norm);
            chunk.norm_chars = left_chars;
        } else {
            views.joined = format!("{left}{}", right.joined);
            chunk.joined_chars = left_chars;
        }
        let rebuilt = TextSegment {
            kinds: segment.kinds,
            aggregate: true,
            raw_chunks: vec![chunk],
            ..TextSegment::new(segment.kind, views)
        };
        if self.crossing_matches(&rebuilt, cx, 1).is_empty() {
            return Vec::new();
        }
        matches
    }

    fn masked_aggregate_left(&self, chunks: &[TailChunk]) -> (String, bool) {
        let separator = if self.view == View::AggregateNorm {
            GUARD_BOUNDARY_MARKER
        } else {
            ""
        };
        let separator_chars = separator.chars().count();
        let limit = self.max_match_chars.unwrap_or(usize::MAX);
        let mut parts = Vec::new();
        let (mut changed, mut chars) = (false, 0);
        for chunk in chunks.iter().rev() {
            if chars > limit {
                break;
            }
            let (views, piece_changed) = match &chunk.piece {
                Some(piece) => self.masked_piece_views(piece),
                None => (Rc::new(Views::default()), false),
            };
            let text = segment_view(&views, self.view).to_owned();
            chars += text.chars().count() + separator_chars;
            changed |= piece_changed;
            parts.push(text);
        }
        parts.reverse();
        (parts.join(separator), changed)
    }

    fn crossing_matches(
        &self,
        segment: &TextSegment,
        cx: MatchContext<'_>,
        limit: usize,
    ) -> Vec<Match> {
        let Some((view, weight)) = self.match_input(segment, cx) else {
            return Vec::new();
        };
        let Some(pattern) = self.pattern.as_ref() else {
            return Vec::new();
        };
        let window = self.max_match_chars.unwrap_or(0) + 1;
        let (left_end, right_start) = aggregate_view_split(segment, self.view, view);
        let offset = byte_offset_before_chars(view, left_end, window);
        let end = right_start + byte_offset_after_chars(&view[right_start..], window);
        let text = &view[offset..end];
        let left_end = left_end - offset;
        let right_start = right_start - offset;
        let mut matches = Vec::new();
        let mut from = 0;
        let cap = limit.max(1);
        while from < left_end && matches.len() < cap {
            let Some(found) = pattern.find(&text[from..]) else {
                break;
            };
            let (start, stop) = (from + found.start, from + found.end);
            if start >= left_end {
                break;
            }
            if stop > right_start {
                matches.push(self.new_match(segment, &text[start..stop], weight));
                from = stop;
                continue;
            }
            from = start + text[start..].chars().next().map_or(1, char::len_utf8);
        }
        matches
    }

    pub fn match_segment_text(
        &self,
        segment: &TextSegment,
        cx: MatchContext<'_>,
        limit: usize,
    ) -> Vec<Match> {
        let Some((text, weight)) = self.match_input(segment, cx) else {
            return Vec::new();
        };
        let limit = limit.max(1);
        let matches = self.match_text(segment, Input { text, weight }, limit);
        if !matches.is_empty() || self.view != View::Raw {
            return matches;
        }
        let normalized = normalized_raw_fallback(segment, text);
        if normalized == text {
            return Vec::new();
        }
        self.match_text(
            segment,
            Input {
                text: &normalized,
                weight,
            },
            limit,
        )
    }

    fn match_text(
        &self,
        segment: &TextSegment,
        Input { text, weight }: Input<'_>,
        limit: usize,
    ) -> Vec<Match> {
        match (self.rule_type, self.pattern.as_ref()) {
            (RuleType::Regex, Some(pattern)) if limit == 1 => {
                pattern.find(text).map_or_else(Vec::new, |found| {
                    vec![self.new_match(segment, &text[found], weight)]
                })
            }
            (RuleType::Regex, Some(pattern)) => pattern
                .find_all(text, limit)
                .into_iter()
                .map(|found| self.new_match(segment, &text[found], weight))
                .collect(),
            (RuleType::Regex, None) => Vec::new(),
            (RuleType::Phrases, _) => self
                .phrases
                .iter()
                .filter(|phrase| phrase_matches(text, phrase, self.match_mode))
                .take(limit)
                .map(|phrase| self.new_match(segment, phrase, weight))
                .collect(),
        }
    }

    fn match_input<'s>(
        &self,
        segment: &'s TextSegment,
        cx: MatchContext<'_>,
    ) -> Option<(&'s str, f64)> {
        if !self.applies_to(segment) {
            return None;
        }
        let aggregate_view = matches!(
            self.view,
            View::Raw | View::AggregateNorm | View::AggregateJoined
        );
        if segment.aggregate && !aggregate_view {
            return None;
        }
        let text = segment_view(&segment.views, self.view);
        if text.trim().is_empty() || !self.literal_prefilter_passes(segment, text, cx) {
            return None;
        }
        let weight = self.weight
            * segment_weight_multiplier(cx.policy, segment)
            * cx.policy.view_multiplier(self.view);
        (weight > 0.0).then_some((text, weight))
    }

    fn cached_literals_pass(
        &self,
        segment: &TextSegment,
        (slot, text): (LiteralSlot, &str),
        cx: MatchContext<'_>,
    ) -> Option<bool> {
        let (filter, cache) = (cx.filter?, segment.literals.as_ref()?);
        if self.required_literal_masks.is_empty() {
            return None;
        }
        let found = cache.borrow_mut().find(filter, slot, text);
        Some(branches_pass(&found, &self.required_literal_masks))
    }

    pub fn literal_prefilter_passes(
        &self,
        segment: &TextSegment,
        text: &str,
        cx: MatchContext<'_>,
    ) -> bool {
        if self.view != View::Raw {
            let slot = if self.view.is_joined() {
                LiteralSlot::Joined
            } else {
                LiteralSlot::Norm
            };
            if let Some(passed) = self.cached_literals_pass(segment, (slot, text), cx) {
                return passed;
            }
            if !self.required_literal_branches.is_empty() {
                return self
                    .required_literal_branches
                    .iter()
                    .any(|branch| contains_all_literal_groups(text, branch));
            }
            return contains_all_literal_groups(text, &self.required_literal_groups);
        }
        let slot = if segment.aggregate {
            LiteralSlot::AggregateRawNorm
        } else {
            LiteralSlot::Norm
        };
        let raw_norm = segment.raw_normalized_view();
        let passed = self
            .cached_literals_pass(segment, (slot, raw_norm), cx)
            .unwrap_or_else(|| {
                contains_all_literal_groups(raw_norm, &self.required_literal_groups)
            });
        passed
            || (!self.raw_case_prefilter.is_empty()
                && contains_all_literal_groups(raw_norm, &self.raw_case_stable_prefilter)
                && text.bytes().any(|byte| byte.is_ascii_uppercase())
                && contains_all_literal_groups_ascii_fold(text, &self.raw_case_prefilter))
    }

    pub fn new_match(&self, segment: &TextSegment, span: &str, weight: f64) -> Match {
        let trimmed = span.trim().as_bytes();
        Match {
            id: self.id.clone(),
            family: self.family.clone(),
            action: self.action.as_str().to_owned(),
            view: self.view.as_str().to_owned(),
            segment: segment.kind.as_str().to_owned(),
            span: trimmed[..trimmed.len().min(MAX_SPAN_BYTES)].to_vec(),
            weight,
        }
    }
}

fn normalized_raw_fallback(segment: &TextSegment, text: &str) -> String {
    if segment.aggregate {
        return segment.raw_norm.clone();
    }
    match &segment.piece {
        Some(piece) if text == piece.views.raw => piece.normalized_raw().to_owned(),
        _ => normalize_view(text),
    }
}

fn aggregate_view_split(segment: &TextSegment, view: View, text: &str) -> (usize, usize) {
    let chars: usize = segment
        .raw_chunks
        .iter()
        .map(|chunk| match view {
            View::AggregateNorm => chunk.norm_chars,
            View::AggregateJoined => chunk.joined_chars,
            View::Raw | View::Norm | View::Joined => chunk.raw_chars,
        })
        .sum();
    let left_end = byte_offset_after_chars(text, chars);
    if view == View::AggregateNorm {
        return (
            left_end,
            text.len().min(left_end + GUARD_BOUNDARY_MARKER.len()),
        );
    }
    (left_end, left_end)
}

fn byte_offset_before_chars(text: &str, end: usize, count: usize) -> usize {
    text[..end]
        .char_indices()
        .rev()
        .take(count)
        .last()
        .map_or(end, |(index, _)| index)
}

fn byte_offset_after_chars(text: &str, count: usize) -> usize {
    text.char_indices()
        .nth(count)
        .map_or(text.len(), |(index, _)| index)
}

fn segment_weight_multiplier(policy: &CompiledPolicy, segment: &TextSegment) -> f64 {
    if !segment.aggregate || segment.kinds.is_empty() {
        return policy.segment_multiplier(segment.kind);
    }
    SegmentKind::ALL
        .into_iter()
        .filter(|kind| segment.kinds.contains(*kind))
        .map(|kind| policy.segment_multiplier(kind))
        .fold(0.0, f64::max)
}

pub fn contains_all_literal_groups(text: &str, groups: &[Vec<String>]) -> bool {
    groups
        .iter()
        .all(|group| group.iter().any(|literal| text.contains(literal.as_str())))
}

pub fn contains_all_literal_groups_ascii_fold(text: &str, groups: &[Vec<String>]) -> bool {
    groups.iter().all(|group| {
        group
            .iter()
            .any(|literal| contains_ascii_fold(text.as_bytes(), literal.as_bytes()))
    })
}

pub fn contains_bytes(text: &[u8], literal: &[u8]) -> bool {
    literal.is_empty() || text.windows(literal.len()).any(|window| window == literal)
}

pub fn contains_ascii_fold(text: &[u8], literal: &[u8]) -> bool {
    if contains_bytes(text, literal) {
        return true;
    }
    if literal.is_empty() || literal.len() > text.len() || !literal.is_ascii() {
        return false;
    }
    text.windows(literal.len())
        .any(|window| window.eq_ignore_ascii_case(literal))
}

fn is_token_char(value: Option<char>) -> bool {
    value.is_some_and(|value| is_letter(value) || is_number(value))
}

pub fn phrase_matches(text: &str, phrase: &str, mode: MatchMode) -> bool {
    if mode != MatchMode::Token {
        return text.contains(phrase);
    }
    let mut start = 0;
    while start + phrase.len() <= text.len() {
        let Some(found) = text[start..].find(phrase) else {
            return false;
        };
        let index = start + found;
        let after = index + phrase.len();
        let before_ok = !is_token_char(text[..index].chars().next_back());
        let after_ok = !is_token_char(text[after..].chars().next());
        if before_ok && after_ok {
            return true;
        }
        start = index + text[index..].chars().next().map_or(1, char::len_utf8);
    }
    false
}
