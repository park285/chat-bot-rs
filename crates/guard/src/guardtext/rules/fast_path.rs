use super::super::admission::contextual_admission_candidate;
use super::super::base64::{self as b64, Candidate};
use super::super::contribution::{
    Reading, matching_contextual_decoded_contribution, matching_decoded_contribution_details,
};
use super::super::decode::{self, DecodeResult, DecodeStatus};
use super::super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::super::surface::{
    MAX_SHORT_BASE64_CANDIDATE_LEN, MIN_SHORT_BASE64_LEN, has_plausible_short_rule_decode_surface,
    looks_like_embedded_base64,
};
use super::super::work::{Contribute, Work, consume_context_decode_scan};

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
            short_rule_candidate_contribution(&mut self.work, reading, matcher);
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
    matcher: Contribute<'_>,
) -> (String, bool, DecodeStatus) {
    let (mut contributes, nested, mut status) =
        matching_decoded_contribution_details(reading.decoded, matcher);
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
            matching_contextual_decoded_contribution(work, reading, &nested, matcher);
    }
    if !status.is_complete() || !contributes {
        return (contextual, false, status);
    }
    (contextual, true, DecodeStatus::default())
}
