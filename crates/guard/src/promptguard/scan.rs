use crate::guardtext::{
    DecodeResult, DecodeStatus, RuleCallbacks, RuleRegionDecoder, Views,
    decode_candidates_with_context_for_rule_owner, decoded_candidate_fits_budget,
    has_potential_rule_decode_surface, normalize_views, walk_flat_base64_readings,
};
use chatbot_platform::plaintext;

use super::aggregate::{Phase, walk_evaluation_parts};
use super::engine::Engine;
use super::evaluation::EvaluationState;
use super::matching::{
    contains_all_literal_groups, contains_ascii_fold, contains_bytes, segment_view,
};
use super::policy::{SegmentKind, View};
use super::rulepack::CompiledRule;
use super::segments::{TextSegment, first_chars, last_chars};
use super::types::{Decision, Evaluation, Match};

const MAX_BASE64_CANDIDATES: usize = 8;
const MAX_DECODED_RULE_FRAGMENT_BYTES: usize = 14;

#[derive(Default)]
struct RuleHits {
    raw: Vec<Match>,
    aggregate: Vec<Match>,
}

impl RuleHits {
    const fn remaining(&self, phase: Phase, max: usize) -> usize {
        match phase {
            Phase::Raw => max.saturating_sub(self.raw.len()),
            Phase::Aggregate if self.raw.len() == max => 0,
            Phase::Aggregate => max.saturating_sub(self.aggregate.len()),
        }
    }

    fn record(&mut self, phase: Phase, matches: Vec<Match>) {
        let found = match phase {
            Phase::Raw => &mut self.raw,
            Phase::Aggregate => &mut self.aggregate,
        };
        if found.is_empty() {
            *found = matches;
        } else {
            found.extend(matches);
        }
    }
}

impl Engine {
    pub fn rule_matches(&self, rule: usize, segment: &TextSegment, limit: usize) -> Vec<Match> {
        self.rules[rule].match_segment(segment, self.cx(), limit)
    }

    pub fn evaluate_text_parts(&self, parts: &[&str]) -> Evaluation {
        let rules = &self.rules;
        let mut hits = Vec::<RuleHits>::new();
        let cx = self.cx();
        walk_evaluation_parts(parts, &self.aggregate, &mut |phase, segment| {
            if cx.filter.is_some_and(|filter| !segment.may_match(filter)) {
                return;
            }
            for (index, rule) in rules.iter().enumerate() {
                let remaining = hits.get(index).map_or(rule.max_occurrences, |entry| {
                    entry.remaining(phase, rule.max_occurrences)
                });
                if remaining == 0 {
                    continue;
                }
                let matches = rule.match_segment(segment, cx, remaining);
                if matches.is_empty() {
                    continue;
                }
                if hits.is_empty() {
                    hits.resize_with(rules.len(), RuleHits::default);
                }
                hits[index].record(phase, matches);
            }
        });
        let mut state = EvaluationState::default();
        for (rule, entry) in rules.iter().zip(hits) {
            let remaining = rule.max_occurrences.saturating_sub(entry.raw.len());
            state.apply_hits(entry.raw);
            state.apply_hits(entry.aggregate.into_iter().take(remaining));
        }
        state.evaluation(&self.policy)
    }

    pub fn evaluate_segments_with_base(
        &self,
        base: &Evaluation,
        segments: &[TextSegment],
    ) -> Evaluation {
        let mut state = EvaluationState::default();
        let mut position = 0;
        for (index, rule) in self.rules.iter().enumerate() {
            let start = position;
            while base.hits.get(position).is_some_and(|hit| hit.id == rule.id) {
                position += 1;
            }
            state.apply_hits(base.hits[start..position].iter().cloned());
            let mut remaining = rule.max_occurrences.saturating_sub(position - start);
            for segment in segments {
                if remaining == 0 {
                    break;
                }
                let matched = self.rule_matches(index, segment, remaining);
                remaining = remaining.saturating_sub(matched.len());
                state.apply_hits(matched);
            }
        }
        state.evaluation(&self.policy)
    }

    pub fn decoded_candidates(
        &self,
        raw: &Evaluation,
        result: &DecodeResult,
        blocking: Option<&str>,
    ) -> Vec<TextSegment> {
        let mut segments: Vec<TextSegment> = result
            .candidates
            .iter()
            .filter(|candidate| decoded_candidate_fits_budget(candidate))
            .map(|candidate| TextSegment::plain(candidate))
            .collect();
        let scored = segments.len().min(MAX_BASE64_CANDIDATES);
        if let Some(candidate) =
            blocking.filter(|candidate| decoded_candidate_fits_budget(candidate))
            && !segments
                .iter()
                .any(|segment| segment.views.raw == candidate)
        {
            segments.push(TextSegment::plain(candidate));
        }
        if scored == segments.len() {
            return segments;
        }
        let blocks = |items: &[TextSegment]| {
            self.evaluate_segments_with_base(raw, items).decision == Decision::Block
        };
        if blocks(&segments[..scored]) || !blocks(&segments) {
            segments.truncate(scored);
            return segments;
        }
        let (mut start, mut end) = (scored + 1, segments.len());
        while start < end {
            let middle = start + (end - start) / 2;
            if blocks(&segments[..middle]) {
                end = middle;
            } else {
                start = middle + 1;
            }
        }
        segments.truncate(start);
        for index in (scored..start).rev() {
            let removed = segments.remove(index);
            if !blocks(&segments) {
                segments.insert(index, removed);
            }
        }
        segments
    }

    pub fn decoded_segments_with_parts(
        &self,
        parts: &[&str],
        raw: &Evaluation,
    ) -> (Vec<TextSegment>, DecodeStatus) {
        let mut all_segments = Vec::new();
        let mut status = DecodeStatus::default();
        for part in parts {
            let (segments, part_status) = self.decoded_segments_with_raw(part, raw, None);
            if all_segments.is_empty() {
                all_segments = segments;
            } else {
                all_segments.extend(segments);
            }
            status |= part_status;
        }
        (all_segments, status)
    }

    pub fn decoded_segments_with_raw(
        &self,
        input: &str,
        raw: &Evaluation,
        budget: Option<&mut RuleRegionDecoder>,
    ) -> (Vec<TextSegment>, DecodeStatus) {
        if !has_potential_rule_decode_surface(input) {
            return (Vec::new(), DecodeStatus::default());
        }
        let may = |candidate: &str| self.candidate_may_contribute(candidate);
        let context = |input: &str, start: usize, end: usize, decoded: &str| {
            self.context_may_contribute(input, start, end, decoded)
        };
        let oversized = |original: &str, decoded: &str, bounded: &[String]| {
            self.oversized_would_block(original, decoded, bounded)
        };
        let would_block = |candidate: &str| self.candidate_would_block(candidate);
        let cannot = |input: &str| self.input_cannot_contribute(input);
        let callbacks = RuleCallbacks {
            may_contribute: &may,
            context_may_contribute: &context,
            oversized_would_block: &oversized,
            candidate_would_block: &would_block,
            input_cannot_contribute: &cannot,
        };
        let (result, blocking) =
            decode_candidates_with_context_for_rule_owner(input, callbacks, budget);
        let segments = self.decoded_candidates(raw, &result, blocking.as_deref());
        (segments, result.status)
    }

    fn candidate_would_block(&self, candidate: &str) -> bool {
        self.evaluate_segments_with_base(&Evaluation::default(), &[TextSegment::plain(candidate)])
            .decision
            == Decision::Block
    }

    fn oversized_would_block(&self, original: &str, decoded: &str, bounded: &[String]) -> bool {
        let raw = self.evaluate_text_parts(&[original]);
        if self
            .evaluate_segments_with_base(&raw, &[TextSegment::plain(decoded)])
            .decision
            != Decision::Block
        {
            return false;
        }
        let segments: Vec<TextSegment> = bounded
            .iter()
            .map(|candidate| TextSegment::plain(candidate))
            .collect();
        self.evaluate_segments_with_base(&raw, &segments).decision != Decision::Block
    }

    fn input_cannot_contribute(&self, input: &str) -> bool {
        if !self.proof.is_active() {
            return false;
        }
        let mut proof = self.proof.proof();
        walk_flat_base64_readings(input, &mut |readings: &[&str]| {
            proof.visit(readings, None);
            !proof.may_contribute()
        })
    }

    pub fn candidate_may_contribute(&self, candidate: &str) -> bool {
        let views = normalize_views(candidate);
        let short = candidate.len() <= MAX_DECODED_RULE_FRAGMENT_BYTES;
        if short && views.raw.contains(['<', '>', '/', ':', '：']) {
            return true;
        }
        if short {
            let upper = has_ascii_upper(&views.raw);
            let mut lower = None;
            return self.rules.iter().any(|rule| {
                rule.required_literal_groups.is_empty()
                    || overlaps_required_literals(
                        contribution_view(rule, &views),
                        &rule.required_literal_groups,
                    )
                    || (rule.view == View::Raw
                        && upper
                        && !rule.raw_case_prefilter.is_empty()
                        && overlaps_required_literals(
                            lower.get_or_insert_with(|| plaintext::lower(&views.raw)),
                            &rule.raw_case_prefilter,
                        ))
            });
        }
        let segment = TextSegment::new(SegmentKind::Plain, views);
        self.rules.iter().any(|rule| {
            if rule.required_literal_groups.is_empty() {
                return true;
            }
            let text = segment_view(&segment.views, rule.view);
            if rule.view != View::Raw && !rule.required_literal_branches.is_empty() {
                return contains_all_literal_groups(text, &rule.required_literal_groups);
            }
            rule.literal_prefilter_passes(&segment, text, self.cx())
        })
    }

    fn context_may_contribute(&self, input: &str, start: usize, end: usize, decoded: &str) -> bool {
        let chars = self.context_chars;
        if start > end || end > input.len() || chars == 0 {
            return false;
        }
        let left = last_chars(&input[..start], chars);
        let right = first_chars(&input[end..], chars);
        if !self.boundary_completes_literal(left, decoded, right) {
            return false;
        }
        self.candidate_may_contribute(&format!("{}{decoded}{}", &input[..start], &input[end..]))
    }

    fn boundary_completes_literal(&self, left: &str, decoded: &str, right: &str) -> bool {
        let mut window = String::with_capacity(left.len() + decoded.len() + right.len());
        window.push_str(left);
        window.push_str(decoded);
        let left_decoded = normalize_views(&window);
        window.push_str(right);
        let combined = normalize_views(&window);
        let left_views = normalize_views(left);
        self.rules
            .iter()
            .any(|rule| completes_literal(rule, &combined, &left_views, &left_decoded))
    }
}

fn completes_literal(
    rule: &CompiledRule,
    combined: &Views,
    left: &Views,
    left_decoded: &Views,
) -> bool {
    let text = contribution_view(rule, combined).as_bytes();
    let start = contribution_view(rule, left).len();
    let end = contribution_view(rule, left_decoded).len();
    if rule
        .required_literal_groups
        .iter()
        .flatten()
        .any(|literal| literal_near(text, literal.as_bytes(), start, end, contains_bytes))
    {
        return true;
    }
    if rule.raw_case_prefilter.is_empty() || !has_ascii_upper(&combined.raw) {
        return false;
    }
    rule.raw_case_prefilter.iter().flatten().any(|literal| {
        literal_near(
            combined.raw.as_bytes(),
            literal.as_bytes(),
            left.raw.len(),
            left_decoded.raw.len(),
            contains_ascii_fold,
        )
    })
}

type ByteMatcher = fn(&[u8], &[u8]) -> bool;

fn literal_near(
    text: &[u8],
    literal: &[u8],
    start: usize,
    end: usize,
    matcher: ByteMatcher,
) -> bool {
    if literal.is_empty() || start > end || start > text.len() {
        return false;
    }
    let end = end.min(text.len());
    let window_start = start.saturating_sub(literal.len());
    let window_end = text.len().min(end + literal.len());
    matcher(&text[window_start..window_end], literal)
}

pub fn contribution_view<'v>(rule: &CompiledRule, views: &'v Views) -> &'v str {
    if rule.view.is_joined() {
        &views.joined
    } else {
        &views.norm
    }
}

fn has_ascii_upper(text: &str) -> bool {
    text.bytes().any(|byte| byte.is_ascii_uppercase())
}

fn overlaps_required_literals(text: &str, groups: &[Vec<String>]) -> bool {
    !text.is_empty()
        && groups
            .iter()
            .flatten()
            .any(|literal| overlaps_literal(text, literal))
}

fn overlaps_literal(text: &str, literal: &str) -> bool {
    if literal.is_empty() {
        return false;
    }
    if text.contains(literal) {
        return true;
    }
    let mut start = None;
    for (index, value) in text.char_indices() {
        if crate::guardtext::is_letter(value) || crate::guardtext::is_number(value) {
            start.get_or_insert(index);
            continue;
        }
        if let Some(from) = start.take()
            && run_overlaps_literal(&text[from..index], literal)
        {
            return true;
        }
    }
    start.is_some_and(|from| run_overlaps_literal(&text[from..], literal))
}

fn run_overlaps_literal(run: &str, literal: &str) -> bool {
    let minimum = if run.is_ascii() { 3 } else { 2 };
    if run.chars().count() < minimum {
        return false;
    }
    literal.contains(run)
        || run.char_indices().skip(1).any(|(at, _)| {
            let (head, tail) = run.split_at(at);
            (tail.chars().count() >= minimum && literal.starts_with(tail))
                || (head.chars().count() >= minimum && literal.ends_with(head))
        })
}

pub fn required_literal_context_chars(rules: &[CompiledRule]) -> usize {
    rules
        .iter()
        .flat_map(|rule| rule.required_literal_groups.iter().flatten())
        .map(|literal| literal.chars().count())
        .max()
        .unwrap_or(0)
        .saturating_sub(1)
}
