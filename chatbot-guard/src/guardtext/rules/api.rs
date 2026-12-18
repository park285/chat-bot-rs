use std::cell::RefCell;

use super::super::admission::contextual_admission_candidate;
use super::super::context::decode_candidates_with_context;
use super::super::contribution::Reading;
use super::super::decode::{self, DecodeResult, DecodeStatus, MAX_DECODED_CANDIDATE_LEN, Span};
use super::super::normalize::normalize_encoding_syntax;
use super::super::regions::RuleRegionDecoder;
use super::super::semantic::{decode_semantic_rule_input, merge_semantic_candidates};
use super::super::work::{Contribute, EmbeddedMatcher, Matchers, OversizedMatcher, Work};
use super::context::{
    Proof, RuleRoots, decode_rule_context, has_plausible_short_rule_decode_surface,
};
use super::preflight::rule_decode_preflight;
use super::space::normalize_single_space_base64;

#[derive(Clone, Copy, Default)]
pub struct RuleCallbacks<'a> {
    pub may_contribute: Option<Contribute<'a>>,
    pub context_may_contribute: Option<EmbeddedMatcher<'a>>,
    pub oversized_would_block: Option<OversizedMatcher<'a>>,
    pub candidate_would_block: Option<Contribute<'a>>,
    pub input_cannot_contribute: Option<Contribute<'a>>,
}

fn normalized_rule_decode_input(input: &str, needed: bool) -> String {
    if !needed {
        return String::new();
    }
    let normalized = normalize_encoding_syntax(input);
    if normalized == input {
        return String::new();
    }
    normalized
}

pub fn has_potential_rule_decode_surface(input: &str) -> bool {
    let (potential, needs_normalization) = rule_decode_preflight(input);
    if potential {
        return true;
    }
    let normalized = normalized_rule_decode_input(input, needs_normalization);
    if !normalized.is_empty()
        && (decode::has_potential_decode_surface(&normalized)
            || has_plausible_short_rule_decode_surface(&normalized))
    {
        return true;
    }
    matches!(
        normalize_single_space_base64(input),
        std::borrow::Cow::Owned(_)
    )
}

pub const fn decoded_candidate_fits_budget(candidate: &str) -> bool {
    candidate.len() <= MAX_DECODED_CANDIDATE_LEN
}

pub fn prepare_rule_input(
    input: &str,
    contribute: Option<Contribute<'_>>,
) -> (String, DecodeResult) {
    let semantic = decode_semantic_rule_input(input, contribute);
    let mut result = DecodeResult::with_candidates(semantic.candidates);
    result.status = semantic.status;
    (semantic.projected, result)
}

fn merge_split_base64_readings(mut original: DecodeResult, joined: &DecodeResult) -> DecodeResult {
    if joined.candidates.is_empty() {
        original.status |= joined.status;
        return original;
    }
    let mut merged = merge_semantic_candidates(&joined.candidates, &original);
    if joined.is_complete() {
        merged.status = joined.status;
    }
    merged
}

pub fn decode_candidates_with_context_for_rules(
    input: &str,
    contribute: Option<Contribute<'_>>,
) -> DecodeResult {
    let Some(contribute) = contribute else {
        return decode_candidates_with_context(input);
    };
    let matchers = Matchers::contributing(Some(contribute));
    let result = decode_for_rules(input, matchers, None);
    match normalize_single_space_base64(input) {
        std::borrow::Cow::Owned(joined) => {
            merge_split_base64_readings(result, &decode_for_rules(&joined, matchers, None))
        }
        std::borrow::Cow::Borrowed(_) => result,
    }
}

struct OwnerProof<'p> {
    cannot_contribute: Option<Contribute<'p>>,
    work: Option<&'p mut Work>,
    owner: bool,
}

fn decode_for_rules(
    input: &str,
    matchers: Matchers<'_>,
    proof: Option<&mut OwnerProof<'_>>,
) -> DecodeResult {
    let owner = proof.as_ref().is_some_and(|proof| proof.owner);
    let mut proof = proof;
    let mut admitted = DecodeStatus::default();
    if let Some(work) = proof.as_mut().and_then(|proof| proof.work.as_deref_mut()) {
        work.consume_context(&mut admitted, input.len());
    }
    let semantic = decode_semantic_rule_input(input, matchers.contribute);
    let status = semantic.status | admitted;
    if !status.is_complete() {
        let mut partial = DecodeResult::with_candidates(semantic.candidates);
        partial.status = status;
        return partial;
    }
    let input = semantic.projected.as_str();
    let (original_potential, needs_normalization) = rule_decode_preflight(input);
    if owner && !original_potential && !needs_normalization {
        return DecodeResult::with_candidates(semantic.candidates);
    }
    let normalized = normalized_rule_decode_input(input, needs_normalization);
    let mut matchers = matchers;
    if !owner
        || (input.len() <= MAX_DECODED_CANDIDATE_LEN
            && normalized.len() <= MAX_DECODED_CANDIDATE_LEN)
    {
        matchers.oversized = None;
    }
    let roots = RuleRoots {
        input,
        normalized: &normalized,
        original_potential,
    };
    let rule_proof = match proof {
        Some(proof) => Proof {
            cannot_contribute: proof.cannot_contribute,
            work: proof.work.as_deref_mut(),
        },
        None => Proof {
            cannot_contribute: None,
            work: None,
        },
    };
    let decoded = decode_rule_context(&roots, matchers, rule_proof);
    if semantic.candidates.is_empty() {
        return decoded;
    }
    merge_semantic_candidates(&semantic.candidates, &decoded)
}

fn decode_for_rule_owner(
    input: &str,
    matchers: Matchers<'_>,
    proof: &mut OwnerProof<'_>,
) -> DecodeResult {
    if matchers.contribute.is_none() {
        return decode_candidates_with_context(input);
    }
    let result = decode_for_rules(input, matchers, Some(proof));
    match normalize_single_space_base64(input) {
        std::borrow::Cow::Owned(joined) => {
            merge_split_base64_readings(result, &decode_for_rules(&joined, matchers, Some(proof)))
        }
        std::borrow::Cow::Borrowed(_) => result,
    }
}

struct BlockWitness<'c> {
    blocking: RefCell<String>,
    would_block: Contribute<'c>,
}

impl BlockWitness<'_> {
    fn observe(&self, contributes: bool, candidate: &str) -> bool {
        if contributes && self.blocking.borrow().is_empty() && (self.would_block)(candidate) {
            candidate.clone_into(&mut self.blocking.borrow_mut());
        }
        contributes
    }

    fn observe_context(&self, contributes: bool, reading: Reading<'_>) -> bool {
        if !contributes || !self.blocking.borrow().is_empty() {
            return contributes;
        }
        if let Some(contextual) =
            contextual_admission_candidate(reading.input, reading.span, reading.decoded)
            && (self.would_block)(&contextual)
        {
            *self.blocking.borrow_mut() = contextual;
        }
        contributes
    }

    fn into_witness(self) -> Option<String> {
        Some(self.blocking.into_inner()).filter(|value| !value.is_empty())
    }
}

pub fn decode_candidates_with_context_for_rule_owner(
    input: &str,
    callbacks: RuleCallbacks<'_>,
    budget: Option<&mut RuleRegionDecoder>,
) -> (DecodeResult, Option<String>) {
    let (Some(may), Some(would_block)) =
        (callbacks.may_contribute, callbacks.candidate_would_block)
    else {
        let base = Matchers {
            contribute: callbacks.may_contribute,
            embedded: callbacks.context_may_contribute,
            oversized: callbacks.oversized_would_block,
        };
        let mut proof = OwnerProof {
            cannot_contribute: None,
            work: None,
            owner: true,
        };
        return (decode_for_rule_owner(input, base, &mut proof), None);
    };
    let witness = BlockWitness {
        blocking: RefCell::default(),
        would_block,
    };
    let wrapped_may = |candidate: &str| witness.observe(may(candidate), candidate);
    let wrapped_context = |input: &str, start: usize, end: usize, decoded: &str| {
        let contributes = callbacks
            .context_may_contribute
            .is_some_and(|context| context(input, start, end, decoded));
        let span = Span::new(start, end);
        witness.observe_context(
            contributes,
            Reading {
                input,
                span,
                decoded,
            },
        )
    };
    let matchers = Matchers {
        contribute: Some(&wrapped_may),
        embedded: callbacks
            .context_may_contribute
            .map(|_| &wrapped_context as EmbeddedMatcher<'_>),
        oversized: callbacks.oversized_would_block,
    };
    let has_budget = budget.is_some();
    let mut proof = OwnerProof {
        cannot_contribute: callbacks.input_cannot_contribute.filter(|_| !has_budget),
        work: budget.map(RuleRegionDecoder::proof_work),
        owner: true,
    };
    let result = decode_for_rule_owner(input, matchers, &mut proof);
    (result, witness.into_witness())
}
