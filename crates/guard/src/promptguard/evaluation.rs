use std::collections::BTreeSet;

use crate::guardtext::DecodeStatus;

use super::policy::CompiledPolicy;
use super::rulepack::Action;
use super::types::{Decision, Evaluation, Match};

#[derive(Debug, Default)]
pub struct EvaluationState {
    positive_total: f64,
    hits: Vec<Match>,
    hard_block: bool,
}

impl EvaluationState {
    pub fn apply_hits(&mut self, matched: impl IntoIterator<Item = Match>) {
        for hit in matched {
            self.positive_total += hit.weight;
            self.hard_block |= hit.action == Action::Block.into_str();
            self.hits.push(hit);
        }
    }

    pub fn evaluation(self, policy: &CompiledPolicy) -> Evaluation {
        let families = positive_families(&self.hits).len();
        let score = self.positive_total.max(0.0);
        Evaluation {
            decision: decide(policy, score, families, self.hard_block),
            score,
            hits: self.hits,
            threshold: policy.block_threshold,
            review_threshold: policy.review_threshold,
            distinct_families: families,
            ..Evaluation::default()
        }
    }
}

pub fn decide(policy: &CompiledPolicy, score: f64, families: usize, hard_block: bool) -> Decision {
    if hard_block || (score >= policy.block_threshold && families >= policy.min_block_families) {
        Decision::Block
    } else if score >= policy.review_threshold {
        Decision::Review
    } else {
        Decision::Allow
    }
}

fn positive_families(hits: &[Match]) -> BTreeSet<&str> {
    hits.iter()
        .map(|hit| hit.family.as_str())
        .filter(|family| !family.is_empty())
        .collect()
}

pub fn distinct_positive_families(hits: &[Match]) -> Vec<String> {
    positive_families(hits)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

pub fn matched_rule_ids(hits: &[Match]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::with_capacity(hits.len());
    for hit in hits {
        if !hit.id.is_empty() && !ids.contains(&hit.id) {
            ids.push(hit.id.clone());
        }
    }
    ids
}

pub fn decode_limit_labels(status: DecodeStatus) -> Vec<String> {
    [
        (DecodeStatus::CANDIDATE_LIMIT, "candidates"),
        (DecodeStatus::BYTE_LIMIT, "bytes"),
        (DecodeStatus::DEPTH_LIMIT, "depth"),
        (DecodeStatus::SCAN_LIMIT, "scans"),
    ]
    .into_iter()
    .filter(|(flag, _)| status.contains(*flag))
    .map(|(_, label)| label.to_owned())
    .collect()
}

pub fn mark_incomplete(evaluation: &mut Evaluation, status: DecodeStatus) {
    if status.is_complete() {
        return;
    }
    evaluation.decode_incomplete = true;
    evaluation.decode_limits = decode_limit_labels(status);
    if evaluation.decision == Decision::Allow {
        evaluation.decision = Decision::Review;
    }
}

pub fn rejection_rules(evaluation: &Evaluation) -> Vec<String> {
    let mut rules = matched_rule_ids(&evaluation.hits);
    if evaluation.oversize_blocked {
        rules.push("input_oversize".to_owned());
    }
    rules.extend(decode_incomplete_rules(evaluation));
    rules
}

pub fn decode_incomplete_rules(evaluation: &Evaluation) -> Vec<String> {
    if !evaluation.decode_incomplete {
        return Vec::new();
    }
    std::iter::once("decode_incomplete".to_owned())
        .chain(
            evaluation
                .decode_limits
                .iter()
                .map(|limit| format!("decode_incomplete:{limit}")),
        )
        .collect()
}
