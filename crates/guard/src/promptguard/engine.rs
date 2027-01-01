use crate::guardtext::{WorkUnits, has_independent_rule_regions};

use super::aggregate::AggregatePrefilter;
use super::evaluation::mark_incomplete;
use super::matching::MatchContext;
use super::policy::CompiledPolicy;
use super::proof::DecodeLiteralFilter;
use super::rulepack::{CompiledRule, RequiredLiteralFilter, attach_required_literal_filter};
use super::types::Evaluation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionWork {
    pub budget: WorkUnits,
    pub normalized_segments: usize,
    pub rule_matches: usize,
    pub classified_readings: usize,
    pub proof_visits: usize,
    pub coupled_decodes: usize,
    pub witness_paths: usize,
    pub graph_program_bytes: usize,
}

fn required_literal_context_chars(rules: &[CompiledRule]) -> usize {
    rules
        .iter()
        .flat_map(|rule| rule.required_literal_groups.iter().flatten())
        .map(|literal| literal.chars().count())
        .max()
        .unwrap_or(0)
        .saturating_sub(1)
}

#[derive(Debug)]
pub struct Engine {
    pub policy: CompiledPolicy,
    pub rules: Vec<CompiledRule>,
    filter: Option<RequiredLiteralFilter>,
    pub aggregate: AggregatePrefilter,
    pub proof: DecodeLiteralFilter,
    pub context_chars: usize,
}

impl Engine {
    pub fn new(policy: CompiledPolicy, mut rules: Vec<CompiledRule>) -> Self {
        let filter = attach_required_literal_filter(&mut rules);
        let aggregate = AggregatePrefilter::compile(&rules);
        let proof = DecodeLiteralFilter::compile(&rules);
        let context_chars = required_literal_context_chars(&rules);
        Self {
            policy,
            rules,
            filter,
            aggregate,
            proof,
            context_chars,
        }
    }

    pub const fn cx(&self) -> MatchContext<'_> {
        MatchContext {
            policy: &self.policy,
            filter: self.filter.as_ref(),
        }
    }

    pub fn evaluate_parts(&self, parts: &[&str]) -> Evaluation {
        self.evaluate_parts_with_work(parts).0
    }

    pub fn evaluate_parts_with_work(&self, parts: &[&str]) -> (Evaluation, RegionWork) {
        let raw = self.evaluate_text_parts(parts);
        if parts.iter().any(|part| has_independent_rule_regions(part)) {
            return self.evaluate_decoded_regions_parts(parts, raw);
        }
        let (decoded, status) = self.decoded_segments_with_parts(parts, &raw);
        let mut evaluation = if decoded.is_empty() {
            raw
        } else {
            self.evaluate_segments_with_base(&raw, &decoded)
        };
        mark_incomplete(&mut evaluation, status);
        (evaluation, RegionWork::default())
    }
}

#[cfg(test)]
mod tests;
