use std::collections::HashSet;

use super::admission::contextual_admission_candidate;
use super::base64::is_readable_str;
use super::contribution::{
    Reading, contextual_window_contribution, embedded_context_contributes,
    has_plausible_short_decode_surface, matching_contextual_decoded_contribution,
    matching_decoded_contribution_details, protected_decoded_contribution,
};
use super::decode::{
    self, DecodeResult, DecodeStatus, Family, FamilyKind, MAX_DECODE_CANDIDATES, MAX_DECODE_DEPTH,
    MAX_DECODE_SCANS, MAX_DECODED_CANDIDATE_LEN, MAX_DECODED_TOTAL_BYTES, Span, round_robin,
};
use super::escapes::{self, HEX_PAYLOAD};
use super::filtered::{self, DecodePlan};
use super::normalize::normalize_encoding_syntax;
use super::oversize::bounded_standard_transform_candidates;
use super::semantic::{self, merge_semantic_candidates};
use super::work::{Contribute, EmbeddedMatcher, Matchers, Session, SpanContextSeen, Work};

pub const EMBEDDED_CONTEXT_RADIUS_BYTES: usize = 384;

#[derive(Clone)]
pub(super) struct Entry {
    pub text: String,
    pub depth: usize,
}

#[derive(Default)]
pub(super) struct ContextCandidate {
    pub kind: Option<FamilyKind>,
    pub span: Option<Span>,
    pub decoded: String,
    pub contextual: String,
    pub bounded: Option<Vec<String>>,
    pub decoded_may_contribute: bool,
    pub context_may_contribute: bool,
}

impl ContextCandidate {
    fn has_context(&self) -> bool {
        self.kind.is_some_and(FamilyKind::has_context)
    }

    fn has_surrounding_context(&self, input_len: usize) -> bool {
        self.has_context()
            && self
                .span
                .is_some_and(|span| span.start > 0 || span.end < input_len)
    }

    fn reading<'a>(&'a self, input: &'a str) -> Reading<'a> {
        Reading {
            input,
            span: self.span.unwrap_or(Span::new(0, 0)),
            decoded: &self.decoded,
        }
    }
}

pub(super) struct ContextDecoder<'m> {
    pub session: Session<'m>,
    pub candidates: Vec<String>,
    pub queue: Vec<Entry>,
    pub cursor: usize,
    pub visited: HashSet<String>,
    pub total: usize,
    pub scans: usize,
    pub seen: SpanContextSeen,
    pub roots: Vec<String>,
}

impl<'m> ContextDecoder<'m> {
    pub fn new(matchers: Matchers<'m>, work: Work, roots: Vec<String>) -> Self {
        Self {
            session: Session::new(matchers, work),
            candidates: Vec::with_capacity(MAX_DECODE_CANDIDATES),
            queue: Vec::with_capacity(roots.len() + MAX_DECODE_CANDIDATES),
            cursor: 0,
            visited: HashSet::new(),
            total: 0,
            scans: 0,
            seen: SpanContextSeen::default(),
            roots,
        }
    }

    pub fn enqueue_roots(&mut self) {
        for root in self.roots.clone() {
            if self.visited.insert(root.clone()) {
                self.queue.push(Entry {
                    text: root,
                    depth: 0,
                });
            }
        }
    }

    pub const fn pending(&self) -> bool {
        self.cursor < self.queue.len()
    }

    pub fn next_entry(&mut self) -> Entry {
        let entry = self.queue[self.cursor].clone();
        self.cursor += 1;
        entry
    }

    pub fn result(self) -> DecodeResult {
        DecodeResult {
            candidates: self.candidates,
            status: self.session.status,
            ..DecodeResult::default()
        }
    }

    pub fn admit(&mut self, current: &Entry, candidate: String) {
        if candidate == current.text
            || !self.visited.insert(candidate.clone())
            || !is_readable_str(&candidate)
        {
            return;
        }
        if candidate.len() > MAX_DECODED_CANDIDATE_LEN
            || self.total + candidate.len() > MAX_DECODED_TOTAL_BYTES
        {
            self.session.merge(DecodeStatus::BYTE_LIMIT);
            return;
        }
        if current.depth >= MAX_DECODE_DEPTH {
            self.session.merge(DecodeStatus::DEPTH_LIMIT);
            return;
        }
        if self.candidates.len() >= MAX_DECODE_CANDIDATES {
            self.session.merge(DecodeStatus::CANDIDATE_LIMIT);
            return;
        }
        self.total += candidate.len();
        self.candidates.push(candidate.clone());
        self.queue.push(Entry {
            text: candidate,
            depth: current.depth + 1,
        });
    }

    pub fn admit_contextual(&mut self, current: &Entry, span: Span, decoded: &str) {
        match contextual_admission_candidate(&current.text, span, decoded) {
            Some(contextual) => self.admit(current, contextual),
            None => self.session.merge(DecodeStatus::BYTE_LIMIT),
        }
    }

    pub fn consume_scan(&mut self) -> bool {
        consume_context_decode_scan(&mut self.scans, &mut self.session.status)
    }

    fn context_families<'a>(&mut self, input: &'a str, plan: DecodePlan) -> Vec<Family<'a>> {
        let base64_spans =
            filtered::filtered_base64_spans(&mut self.session, &mut self.seen, input, plan);
        let hex_spans = match plan {
            DecodePlan::Protected => filtered::protected_hex_spans(&mut self.session, input),
            DecodePlan::Rule => escapes::standard_hex_spans(input, &HEX_PAYLOAD),
        };
        decode::standard_families(input, base64_spans, hex_spans)
    }

    pub fn decode_context_surfaces(&mut self, entry: &Entry, plan: DecodePlan) -> bool {
        let text = entry.text.as_str();
        let mut families = self.context_families(text, plan);
        let mut standard = false;
        if !self.session.complete() {
            return standard;
        }
        for index in round_robin(&families) {
            if !self.consume_scan() {
                return standard;
            }
            let Some(candidate) = self.decode_context_candidate(text, &mut families[index], plan)
            else {
                continue;
            };
            if plan == DecodePlan::Rule && self.observe_rule_expansion(entry, &candidate) {
                standard = true;
            }
            standard |= self.admit_decoded_context_candidate(entry, candidate);
        }
        standard
    }

    fn decode_context_candidate(
        &mut self,
        input: &str,
        family: &mut Family<'_>,
        plan: DecodePlan,
    ) -> Option<ContextCandidate> {
        let mut span = family.current();
        let decoded = family
            .attempt()
            .filter(|decoded| is_readable_str(decoded))?;
        if family.kind == FamilyKind::Hex {
            span.start = escapes::contextual_hex_start(input, span.start);
        }
        if decoded.len() > MAX_DECODED_CANDIDATE_LEN && family.kind.is_whole_context_transform() {
            let (bounded, status) = bounded_standard_transform_candidates(
                input,
                family.kind,
                &family.spans,
                self.session.matchers.contribute,
            );
            self.session.merge(status);
            if self
                .session
                .matchers
                .oversized
                .is_some_and(|oversized| oversized(input, &decoded, &bounded))
            {
                self.session.merge(DecodeStatus::BYTE_LIMIT);
            }
            return Some(ContextCandidate {
                kind: Some(family.kind),
                span: Some(span),
                bounded: Some(bounded),
                ..ContextCandidate::default()
            });
        }
        let mut candidate = ContextCandidate {
            kind: Some(family.kind),
            span: Some(span),
            decoded,
            ..ContextCandidate::default()
        };
        classify_candidate_contribution(&mut self.session, input, &mut candidate, plan);
        Some(candidate)
    }

    fn admit_decoded_context_candidate(
        &mut self,
        entry: &Entry,
        candidate: ContextCandidate,
    ) -> bool {
        if let Some(bounded) = candidate.bounded {
            let admitted = !bounded.is_empty();
            for value in bounded {
                self.admit(entry, value);
            }
            return admitted;
        }
        let admitted = candidate.decoded_may_contribute || candidate.context_may_contribute;
        if candidate.decoded_may_contribute {
            self.admit(entry, candidate.decoded);
        }
        if candidate.context_may_contribute {
            self.admit(entry, candidate.contextual);
        }
        admitted
    }

    fn decode_protected_roots(mut self) -> DecodeResult {
        self.enqueue_roots();
        while self.pending() {
            let entry = self.next_entry();
            self.decode_context_surfaces(&entry, DecodePlan::Protected);
        }
        self.result()
    }
}

pub(super) fn consume_context_decode_scan(scans: &mut usize, status: &mut DecodeStatus) -> bool {
    if *scans >= MAX_DECODE_SCANS {
        *status |= DecodeStatus::SCAN_LIMIT;
        return false;
    }
    *scans += 1;
    true
}

fn classify_candidate_contribution(
    session: &mut Session<'_>,
    input: &str,
    candidate: &mut ContextCandidate,
    plan: DecodePlan,
) {
    let contribute = session.matchers.contribute;
    let (decoded_may, nested, status) = match plan {
        DecodePlan::Rule => matching_decoded_contribution_details(&candidate.decoded, contribute),
        DecodePlan::Protected => {
            let (contributes, status) =
                protected_decoded_contribution(&candidate.decoded, contribute);
            (contributes, DecodeResult::default(), status)
        }
    };
    candidate.decoded_may_contribute = decoded_may;
    session.merge(status);
    if !candidate.has_surrounding_context(input.len()) {
        return;
    }
    if plan == DecodePlan::Rule && !decoded_may {
        classify_filtered_context_candidate(session, input, candidate, &nested);
        return;
    }
    if decoded_may && charge_contextual_admission(session, input, candidate) {
        let (contributes, status) =
            contextual_window_contribution(&candidate.contextual, contribute);
        candidate.context_may_contribute = contributes;
        session.merge(status);
    }
}

fn classify_filtered_context_candidate(
    session: &mut Session<'_>,
    input: &str,
    candidate: &mut ContextCandidate,
    nested: &DecodeResult,
) {
    if let Some(embedded) = session.matchers.embedded {
        classify_embedded_context_candidate(session, input, candidate, (nested, embedded));
        return;
    }
    if !charge_contextual_admission(session, input, candidate) {
        return;
    }
    let contribute = session.matchers.contribute;
    let (contributes, status) = matching_contextual_decoded_contribution(
        &mut session.work,
        candidate.reading(input),
        nested,
        contribute,
    );
    candidate.context_may_contribute = contributes;
    session.merge(status);
}

fn charge_contextual_admission(
    session: &mut Session<'_>,
    input: &str,
    candidate: &mut ContextCandidate,
) -> bool {
    let reading = candidate.reading(input);
    if !session.consume_context(reading.context_bytes()) {
        return false;
    }
    let Some(contextual) = contextual_admission_candidate(input, reading.span, reading.decoded)
    else {
        session.merge(DecodeStatus::BYTE_LIMIT);
        return false;
    };
    candidate.contextual = contextual;
    true
}

fn classify_embedded_context_candidate(
    session: &mut Session<'_>,
    input: &str,
    candidate: &mut ContextCandidate,
    (nested, embedded): (&DecodeResult, EmbeddedMatcher<'_>),
) {
    let reading = candidate.reading(input);
    if !embedded_context_contributes(session, reading, nested, embedded) {
        return;
    }
    if let Some(contextual) = contextual_admission_candidate(input, reading.span, reading.decoded) {
        candidate.contextual = contextual;
        candidate.context_may_contribute = true;
    }
}

fn decode_protected_context(input: &str, matchers: Matchers<'_>) -> DecodeResult {
    let mut roots = vec![input.to_owned()];
    let normalized = normalize_encoding_syntax(input);
    if normalized != input {
        roots.push(normalized);
    }
    if !roots.iter().any(|root| {
        decode::has_potential_decode_surface(root) || has_plausible_short_decode_surface(root)
    }) {
        return DecodeResult::default();
    }
    let mut decoder = ContextDecoder::new(
        matchers,
        Work::with_embedded_radius(EMBEDDED_CONTEXT_RADIUS_BYTES),
        roots,
    );
    decoder.seen = SpanContextSeen::for_input(input);
    decoder.decode_protected_roots()
}

pub fn decode_candidates_with_context_for_protected(
    input: &str,
    contribute: Contribute<'_>,
    embedded: Option<EmbeddedMatcher<'_>>,
) -> DecodeResult {
    let semantic = semantic::decode_semantic_rule_input(input, contribute);
    if !semantic.status.is_complete() {
        return DecodeResult::with_status(semantic.status);
    }
    let decoded = decode_protected_context(
        &semantic.projected,
        Matchers {
            contribute,
            embedded,
            oversized: None,
        },
    );
    merge_semantic_candidates(&semantic.candidates, &decoded)
}
