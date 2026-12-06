use std::rc::Rc;

use crate::platform::guardtext::{
    DecodeResult, DecodeStatus, RuleCallbacks, RuleRegionDecoder, Views,
    decode_candidates_with_context_for_rule_owner, decoded_candidate_fits_budget,
    has_potential_rule_decode_surface, normalize_views, walk_flat_base64_readings,
};
use crate::platform::plaintext;

use super::aggregate::{Phase, walk_evaluation_parts};
use super::engine::Engine;
use super::evaluation::EvaluationState;
use super::matching::{
    MatchContext, contains_all_literal_groups, contains_ascii_fold, contains_bytes,
};
use super::policy::{SegmentKind, View};
use super::proof::ProofWords;
use super::rulepack::CompiledRule;
use super::segments::{TextSegment, first_chars, last_chars};
use super::types::{Decision, Evaluation, Match};

const MAX_BASE64_CANDIDATES: usize = 8;
const MAX_DECODED_RULE_FRAGMENT_BYTES: usize = 14;

pub type Segments = Vec<Rc<TextSegment>>;

pub struct Scan<'e> {
    pub engine: &'e Engine,
    pub words: ProofWords,
}

pub fn partition(result: &DecodeResult) -> (Segments, Segments) {
    let mut scored = Vec::with_capacity(result.candidates.len().min(MAX_BASE64_CANDIDATES));
    let mut overflow = Vec::new();
    for candidate in &result.candidates {
        if !decoded_candidate_fits_budget(candidate) {
            continue;
        }
        let segment = plain_segment(candidate);
        if scored.len() < MAX_BASE64_CANDIDATES {
            scored.push(segment);
        } else {
            overflow.push(segment);
        }
    }
    (scored, overflow)
}

pub fn plain_segment(text: &str) -> Rc<TextSegment> {
    Rc::new(TextSegment::new(SegmentKind::Plain, normalize_views(text)))
}

struct RuleHits {
    raw: Vec<Match>,
    aggregate: Vec<Match>,
}

impl RuleHits {
    fn observe(
        &mut self,
        rule: &CompiledRule,
        (phase, segment): (Phase, &TextSegment),
        cx: MatchContext<'_>,
    ) {
        let found = match phase {
            Phase::Raw => &mut self.raw,
            Phase::Aggregate if self.raw.len() == rule.max_occurrences => return,
            Phase::Aggregate => &mut self.aggregate,
        };
        let remaining = rule.max_occurrences.saturating_sub(found.len());
        if remaining > 0 {
            found.extend(rule.match_segment(segment, cx, remaining));
        }
    }
}

impl<'e> Scan<'e> {
    pub fn new(engine: &'e Engine) -> Self {
        Self {
            engine,
            words: ProofWords::default(),
        }
    }

    pub const fn cx(&self) -> MatchContext<'e> {
        self.engine.cx()
    }

    pub fn rule_matches(&self, rule: usize, segment: &Rc<TextSegment>, limit: usize) -> Vec<Match> {
        self.engine.rules[rule].match_segment(segment, self.cx(), limit)
    }

    pub fn evaluate_text_segments(&self, input: &str) -> Evaluation {
        self.evaluate_text_parts(&[input])
    }

    pub fn evaluate_text_parts(&self, parts: &[&str]) -> Evaluation {
        let rules = &self.engine.rules;
        let mut hits: Vec<RuleHits> = rules
            .iter()
            .map(|_| RuleHits {
                raw: Vec::new(),
                aggregate: Vec::new(),
            })
            .collect();
        let cx = self.cx();
        walk_evaluation_parts(parts, &self.engine.aggregate, &mut |phase, segment| {
            for (rule, entry) in rules.iter().zip(hits.iter_mut()) {
                entry.observe(rule, (phase, segment), cx);
            }
        });
        let mut state = EvaluationState::default();
        for (rule, entry) in rules.iter().zip(&hits) {
            state.apply_hits(&entry.raw);
            let remaining = rule
                .max_occurrences
                .saturating_sub(entry.raw.len())
                .min(entry.aggregate.len());
            state.apply_hits(&entry.aggregate[..remaining]);
        }
        state.evaluation(&self.engine.policy)
    }

    pub fn evaluate_segments_with_base(
        &self,
        base: &Evaluation,
        segments: &[Rc<TextSegment>],
    ) -> Evaluation {
        let mut state = EvaluationState::default();
        let mut position = 0;
        for (index, rule) in self.engine.rules.iter().enumerate() {
            let start = position;
            while base.hits.get(position).is_some_and(|hit| hit.id == rule.id) {
                position += 1;
            }
            state.apply_hits(&base.hits[start..position]);
            let remaining = rule.max_occurrences.saturating_sub(position - start);
            if remaining > 0 {
                state.apply_hits(&self.rule_hits(index, segments, remaining));
            }
        }
        state.evaluation(&self.engine.policy)
    }

    fn rule_hits(
        &self,
        rule: usize,
        segments: &[Rc<TextSegment>],
        mut remaining: usize,
    ) -> Vec<Match> {
        let mut hits = Vec::new();
        for segment in segments {
            let matched = self.rule_matches(rule, segment, remaining.max(1));
            remaining = remaining.saturating_sub(matched.len());
            hits.extend(matched);
            if remaining == 0 {
                break;
            }
        }
        hits
    }

    fn segments_block(
        &self,
        raw: &Evaluation,
        scored: &[Rc<TextSegment>],
        overflow: &[Rc<TextSegment>],
    ) -> bool {
        let segments: Segments = scored.iter().chain(overflow).cloned().collect();
        self.evaluate_segments_with_base(raw, &segments).decision == Decision::Block
    }

    pub fn blocking_overflow_segments(
        &self,
        raw: &Evaluation,
        scored: &[Rc<TextSegment>],
        overflow: &[Rc<TextSegment>],
    ) -> Segments {
        if overflow.is_empty()
            || self.segments_block(raw, scored, &[])
            || !self.segments_block(raw, scored, overflow)
        {
            return Vec::new();
        }
        let (mut start, mut end) = (1, overflow.len());
        while start < end {
            let middle = start + (end - start) / 2;
            if self.segments_block(raw, scored, &overflow[..middle]) {
                end = middle;
            } else {
                start = middle + 1;
            }
        }
        let mut witnesses: Segments = overflow[..start].to_vec();
        for index in (0..witnesses.len()).rev() {
            let mut without = witnesses.clone();
            without.remove(index);
            if self.segments_block(raw, scored, &without) {
                witnesses = without;
            }
        }
        witnesses
    }

    pub fn decoded_segments_with_parts(
        &self,
        parts: &[&str],
        raw: &Evaluation,
    ) -> (Segments, DecodeStatus) {
        let mut all_segments = Vec::new();
        let mut status = DecodeStatus::default();
        for part in parts {
            let (segments, part_status) = self.decoded_segments_with_raw(part, raw, None);
            all_segments.extend(segments);
            status |= part_status;
        }
        (all_segments, status)
    }

    pub fn decoded_segments_with_raw(
        &self,
        input: &str,
        raw: &Evaluation,
        budget: Option<&mut RuleRegionDecoder>,
    ) -> (Segments, DecodeStatus) {
        if !has_potential_rule_decode_surface(input) {
            return (Vec::new(), DecodeStatus::default());
        }
        let may = |candidate: &str| self.candidate_may_contribute(candidate);
        let context = |input: &str, start: usize, end: usize, decoded: &str| {
            self.context_may_contribute(input, (start, end), decoded)
        };
        let oversized = |original: &str, decoded: &str, bounded: &[String]| {
            self.oversized_would_block(original, decoded, bounded)
        };
        let would_block = |candidate: &str| self.candidate_would_block(candidate);
        let cannot = |input: &str| self.input_cannot_contribute(input);
        let callbacks = RuleCallbacks {
            may_contribute: Some(&may),
            context_may_contribute: Some(&context),
            oversized_would_block: Some(&oversized),
            candidate_would_block: Some(&would_block),
            input_cannot_contribute: Some(&cannot),
        };
        let (result, blocking) =
            decode_candidates_with_context_for_rule_owner(input, callbacks, budget);
        let (scored, mut overflow) = partition(&result);
        if let Some(candidate) =
            blocking.filter(|candidate| decoded_candidate_fits_budget(candidate))
            && !scored
                .iter()
                .chain(&overflow)
                .any(|segment| segment.views.raw == candidate)
        {
            overflow.push(plain_segment(&candidate));
        }
        let witnesses = self.blocking_overflow_segments(raw, &scored, &overflow);
        (scored.into_iter().chain(witnesses).collect(), result.status)
    }

    fn candidate_would_block(&self, candidate: &str) -> bool {
        self.evaluate_segments_with_base(&Evaluation::default(), &[plain_segment(candidate)])
            .decision
            == Decision::Block
    }

    fn oversized_would_block(&self, original: &str, decoded: &str, bounded: &[String]) -> bool {
        let raw = self.evaluate_text_segments(original);
        if self
            .evaluate_segments_with_base(&raw, &[plain_segment(decoded)])
            .decision
            != Decision::Block
        {
            return false;
        }
        let segments: Segments = bounded
            .iter()
            .map(|candidate| plain_segment(candidate))
            .collect();
        self.evaluate_segments_with_base(&raw, &segments).decision != Decision::Block
    }

    fn input_cannot_contribute(&self, input: &str) -> bool {
        if !self.engine.proof.is_active() {
            return false;
        }
        let mut proof = self.engine.proof.proof();
        walk_flat_base64_readings(input, &mut |readings: &[&str]| {
            proof.visit(readings, &self.words)
        })
    }

    pub fn candidate_may_contribute(&self, candidate: &str) -> bool {
        let views = normalize_views(candidate);
        let short = candidate.len() <= MAX_DECODED_RULE_FRAGMENT_BYTES;
        if short && views.raw.contains(['<', '>', '/', ':', '：']) {
            return true;
        }
        let segment = TextSegment::new(SegmentKind::Plain, views);
        self.engine
            .rules
            .iter()
            .any(|rule| self.rule_may_contribute(rule, &segment, short))
    }

    fn rule_may_contribute(&self, rule: &CompiledRule, segment: &TextSegment, short: bool) -> bool {
        let groups = &rule.required_literal_groups;
        if groups.is_empty() {
            return true;
        }
        let views = &segment.views;
        let text = contribution_view(rule, views);
        if short {
            return overlaps_required_literals(text, groups)
                || (rule.view == View::Raw
                    && has_ascii_upper(&views.raw)
                    && overlaps_required_literals(
                        &plaintext::lower(&views.raw),
                        &rule.raw_case_prefilter,
                    ));
        }
        if rule.view == View::Raw {
            return rule.literal_prefilter_passes(segment, &views.raw, self.cx());
        }
        contains_all_literal_groups(text, groups)
    }

    fn context_may_contribute(
        &self,
        input: &str,
        (start, end): (usize, usize),
        decoded: &str,
    ) -> bool {
        let chars = self.engine.context_chars;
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
        let combined = normalize_views(&format!("{left}{decoded}{right}"));
        let left_views = normalize_views(left);
        let left_decoded = normalize_views(&format!("{left}{decoded}"));
        let bounds = Bounds {
            combined: &combined,
            left: &left_views,
            left_decoded: &left_decoded,
        };
        self.engine.rules.iter().any(|rule| bounds.completes(rule))
    }
}

struct Bounds<'v> {
    combined: &'v Views,
    left: &'v Views,
    left_decoded: &'v Views,
}

impl Bounds<'_> {
    fn completes(&self, rule: &CompiledRule) -> bool {
        let combined = contribution_view(rule, self.combined).as_bytes();
        let start = contribution_view(rule, self.left).len();
        let end = contribution_view(rule, self.left_decoded).len();
        let literals = rule.required_literal_groups.iter().flatten();
        if literals
            .into_iter()
            .any(|literal| literal_near(combined, literal.as_bytes(), (start, end), contains_bytes))
        {
            return true;
        }
        if rule.raw_case_prefilter.is_empty() || !has_ascii_upper(&self.combined.raw) {
            return false;
        }
        let range = (self.left.raw.len(), self.left_decoded.raw.len());
        rule.raw_case_prefilter.iter().flatten().any(|literal| {
            literal_near(
                self.combined.raw.as_bytes(),
                literal.as_bytes(),
                range,
                contains_ascii_fold,
            )
        })
    }
}

type ByteMatcher = fn(&[u8], &[u8]) -> bool;

fn literal_near(
    text: &[u8],
    literal: &[u8],
    (start, end): (usize, usize),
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
        if crate::platform::guardtext::is_letter(value)
            || crate::platform::guardtext::is_number(value)
        {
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
    run.chars().count() >= minimum && (literal.starts_with(run) || literal.ends_with(run))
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
