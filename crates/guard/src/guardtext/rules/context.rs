use super::super::admission::contextual_admission_candidate;
use super::super::base64::{self as b64, Candidate};
use super::super::context::{ContextDecoder, ContextOptions, consume_context_decode_scan};
use super::super::contribution::{
    Reading, looks_like_embedded_base64, matching_contextual_decoded_contribution,
    matching_decoded_contribution_details,
};
use super::super::decode::{
    self, DecodeResult, DecodeStatus, Family, FamilyKind, SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES, Span,
    round_robin,
};
use super::super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::super::work::{Contribute, Matchers, SpanContextSeen, Work};
use super::base64::{plausible_short_base64_value, short_rule_base64_spans};
use super::hex::{matching_short_hex_spans, short_rule_hex_spans};
use super::short_batch::ShortReading;

pub(super) const MAX_SHORT_BASE64_CANDIDATE_LEN: usize = decode::MIN_BASE64_CANDIDATE_LEN - 1;
pub(super) const MIN_REGION_INTERIOR_BASE64_LEN: usize = 8;
pub(super) const MIN_SHORT_BASE64_LEN: usize = 4;

pub(super) struct Proof<'p> {
    pub cannot_contribute: Option<Contribute<'p>>,
    pub work: Option<&'p mut Work>,
}

impl Proof<'_> {
    fn excludes(&self, input: &str, normalized: &str) -> bool {
        self.cannot_contribute
            .is_some_and(|cannot| cannot(input) && (normalized.is_empty() || cannot(normalized)))
    }
}

pub(super) struct RuleRoots<'a> {
    pub input: &'a str,
    pub normalized: &'a str,
    pub original_potential: bool,
}

pub(super) fn decode_rule_context(
    roots: &RuleRoots<'_>,
    matchers: Matchers<'_>,
    proof: Proof<'_>,
) -> DecodeResult {
    let needs_normalization = !roots.normalized.is_empty();
    if !roots.original_potential && !needs_normalization {
        return DecodeResult::default();
    }
    let single = match matchers.contribute {
        Some(matcher)
            if roots.original_potential && !needs_normalization && proof.work.is_none() =>
        {
            decode_single_short_rule_context(roots.input, matcher)
        }
        _ => None,
    };
    if let Some(single) = single.as_ref().filter(|single| single.is_complete()) {
        return single.clone();
    }
    if proof.excludes(roots.input, roots.normalized) {
        return DecodeResult::default();
    }
    if let Some(single) = single {
        return single;
    }
    let normalized_potential = needs_normalization
        && (decode::has_potential_decode_surface(roots.normalized)
            || has_plausible_short_rule_decode_surface(roots.normalized));
    if !roots.original_potential && !normalized_potential {
        return DecodeResult::default();
    }
    let mut decode_roots = vec![roots.input.to_owned()];
    if normalized_potential {
        decode_roots.push(roots.normalized.to_owned());
    }
    new_rule_context_decoder(decode_roots, matchers).decode_rule_roots(proof.work)
}

pub(super) fn new_rule_context_decoder(
    roots: Vec<String>,
    matchers: Matchers<'_>,
) -> ContextDecoder<'_> {
    let seen = roots
        .iter()
        .find(|root| root.len() >= SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES)
        .map_or_else(SpanContextSeen::default, |root| {
            SpanContextSeen::for_input(root)
        });
    let mut decoder = ContextDecoder::new(matchers, Work::default(), roots);
    decoder.seen = seen;
    decoder
}

impl ContextDecoder<'_> {
    pub(super) fn decode_rule_roots(mut self, work: Option<&mut Work>) -> DecodeResult {
        let Some(work) = work else {
            self.enqueue_roots();
            self.expand_rule_queue(false);
            return self.result();
        };
        self.session.work = std::mem::take(work);
        self.enqueue_roots();
        self.expand_rule_queue(false);
        *work = std::mem::take(&mut self.session.work);
        self.result()
    }

    pub(super) fn expand_rule_queue(&mut self, stop_on_status: bool) {
        while self.pending() && (!stop_on_status || self.session.complete()) {
            self.expand_rule_next();
        }
    }

    fn expand_rule_next(&mut self) {
        let entry = self.next_entry();
        let options = ContextOptions {
            include_short: false,
            filter_candidates: true,
            bound_oversized: true,
        };
        let standard = self.decode_context_surfaces(&entry, options);
        if !self.session.complete() || standard {
            return;
        }
        let readings = self.decode_short_rule_surfaces(&entry.text);
        self.admit_short_rule_readings(&entry, readings);
    }

    fn decode_short_rule_surfaces(&mut self, input: &str) -> Vec<ShortReading> {
        let base64_spans = short_rule_base64_spans(&mut self.session, &mut self.seen, input);
        let hex_spans = matching_short_hex_spans(&mut self.session, input);
        let mut families = [
            Family::new(FamilyKind::Base64, input, base64_spans),
            Family::new(FamilyKind::Hex, input, hex_spans),
        ];
        let mut readings = Vec::new();
        for index in round_robin(&families) {
            if !consume_context_decode_scan(&mut self.scans, &mut self.session.status) {
                return readings;
            }
            let family = &mut families[index];
            let mut span = family.current();
            let Some(decoded) = family
                .attempt()
                .filter(|decoded| b64::is_readable_str(decoded))
            else {
                continue;
            };
            if family.kind == FamilyKind::Hex {
                span.start = escapes::contextual_hex_start(input, span.start);
            }
            readings.push(ShortReading {
                span,
                projected: Span::new(0, 0),
                decoded,
            });
        }
        readings
    }
}

enum ScanState {
    Next,
    Fallback,
    Halt,
}

struct ShortRuleFastPath<'a> {
    input: &'a str,
    work: Work,
    scans: usize,
    status: DecodeStatus,
    selected: String,
}

impl ShortRuleFastPath<'_> {
    fn consume(&mut self, candidate: Candidate, matcher: Contribute<'_>) -> ScanState {
        let value = candidate.value(self.input);
        if value.len() < MIN_SHORT_BASE64_LEN || value.len() > MAX_SHORT_BASE64_CANDIDATE_LEN {
            return ScanState::Next;
        }
        let Some(decoded) = b64::decode_readable(value) else {
            return if looks_like_embedded_base64(value) {
                ScanState::Fallback
            } else {
                ScanState::Next
            };
        };
        if !self.work.consume_decode(&mut self.status, value.len()) {
            return ScanState::Halt;
        }
        if !consume_context_decode_scan(&mut self.scans, &mut self.status) {
            return ScanState::Fallback;
        }
        let reading = Reading {
            input: self.input,
            span: candidate.into(),
            decoded: &decoded,
        };
        let (contextual, contributes, status) =
            short_rule_candidate_contribution(&mut self.work, reading, Some(matcher));
        self.status |= status;
        if !self.status.is_complete() {
            return ScanState::Halt;
        }
        if !contributes {
            return ScanState::Next;
        }
        if !self.selected.is_empty() {
            return ScanState::Fallback;
        }
        self.selected = contextual;
        ScanState::Next
    }

    fn halted(self) -> DecodeResult {
        let candidates = Some(self.selected)
            .filter(|selected| !selected.is_empty())
            .into_iter()
            .collect();
        let mut result = DecodeResult::with_candidates(candidates);
        result.status = self.status;
        result
    }

    fn selection(self) -> Option<DecodeResult> {
        if self.selected.is_empty()
            || decode::has_potential_decode_surface(&self.selected)
            || has_plausible_short_rule_decode_surface(&self.selected)
        {
            return None;
        }
        Some(DecodeResult::with_candidates(vec![self.selected]))
    }
}

fn short_rule_fast_path_unsupported(input: &str) -> bool {
    decode::has_potential_decode_surface(input)
        || (escapes::contains_hex_fold(input) && SHORT_HEX_PAYLOAD.is_match(input))
}

pub fn decode_single_short_rule_context(
    input: &str,
    matcher: Contribute<'_>,
) -> Option<DecodeResult> {
    if short_rule_fast_path_unsupported(input) {
        return None;
    }
    let mut path = ShortRuleFastPath {
        input,
        work: Work::default(),
        scans: 0,
        status: DecodeStatus::default(),
        selected: String::new(),
    };
    for candidate in b64::candidates(input) {
        match path.consume(candidate, matcher) {
            ScanState::Next => {}
            ScanState::Fallback => return None,
            ScanState::Halt => return Some(path.halted()),
        }
    }
    path.selection()
}

pub(super) fn short_rule_candidate_contribution(
    work: &mut Work,
    reading: Reading<'_>,
    contribute: Option<Contribute<'_>>,
) -> (String, bool, DecodeStatus) {
    let (mut contributes, nested, mut status) =
        matching_decoded_contribution_details(reading.decoded, contribute);
    if !status.is_complete() {
        return (String::new(), false, status);
    }
    if !work.consume_context(&mut status, reading.context_bytes()) {
        return (String::new(), false, status);
    }
    let Some(contextual) =
        contextual_admission_candidate(reading.input, reading.span, reading.decoded)
    else {
        return (String::new(), false, DecodeStatus::BYTE_LIMIT);
    };
    if !contributes {
        (contributes, status) =
            matching_contextual_decoded_contribution(work, reading, &nested, contribute);
    }
    if !status.is_complete() || !contributes {
        return (contextual, false, status);
    }
    (contextual, true, DecodeStatus::default())
}

pub fn has_plausible_short_rule_decode_surface(input: &str) -> bool {
    if escapes::contains_hex_fold(input)
        && short_rule_hex_spans(input)
            .iter()
            .any(|span| span.end > span.start)
    {
        return true;
    }
    b64::candidates(input)
        .filter(|candidate| candidate.len() >= MIN_SHORT_BASE64_LEN)
        .any(|candidate| {
            let value = candidate.value(input);
            if value.len() <= MAX_SHORT_BASE64_CANDIDATE_LEN {
                plausible_short_base64_value(value)
            } else {
                looks_like_embedded_base64(value)
            }
        })
}
