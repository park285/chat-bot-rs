use std::collections::HashMap;

use super::super::automaton::LiteralAutomaton;
use super::CompiledRule;

pub const REQUIRED_LITERAL_CAPACITY: usize = 512;
const WORDS: usize = REQUIRED_LITERAL_CAPACITY / 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiteralSet([u64; WORDS]);

impl LiteralSet {
    const fn add(&mut self, number: usize) {
        self.0[number / 64] |= 1 << (number % 64);
    }

    fn union(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(other.0) {
            *word |= other;
        }
    }

    pub fn intersects(&self, mask: &Self) -> bool {
        self.0
            .iter()
            .zip(mask.0)
            .any(|(word, mask)| word & mask != 0)
    }
}

#[derive(Debug)]
pub struct RequiredLiteralFilter {
    automaton: LiteralAutomaton,
    outputs: Vec<LiteralSet>,
    pub segment_masks: Option<(LiteralSet, LiteralSet)>,
}

impl RequiredLiteralFilter {
    pub fn scan(&self, text: &str) -> LiteralSet {
        let mut found = LiteralSet::default();
        self.automaton.any_output(text, |state| {
            found.union(&self.outputs[state]);
            false
        });
        found
    }
}

pub fn branches_pass(found: &LiteralSet, branches: &[Vec<LiteralSet>]) -> bool {
    branches
        .iter()
        .any(|branch| branch.iter().all(|mask| found.intersects(mask)))
}

fn required_literal_list(rules: &[CompiledRule]) -> Option<Vec<String>> {
    let mut literals = Vec::new();
    let groups = rules
        .iter()
        .flat_map(CompiledRule::literal_branches)
        .flatten();
    for group in groups {
        if group.iter().any(String::is_empty) {
            return None;
        }
        literals.extend(group.iter().cloned());
    }
    literals.sort();
    literals.dedup();
    (!literals.is_empty() && literals.len() <= REQUIRED_LITERAL_CAPACITY).then_some(literals)
}

type LiteralNumbers = HashMap<String, usize>;

fn group_mask(group: &[String], numbers: &LiteralNumbers) -> LiteralSet {
    let mut mask = LiteralSet::default();
    for literal in group {
        mask.add(numbers[literal]);
    }
    mask
}

fn segment_masks(rules: &[CompiledRule]) -> Option<(LiteralSet, LiteralSet)> {
    let mut norm = LiteralSet::default();
    let mut joined = LiteralSet::default();
    for rule in rules {
        if !rule.raw_case_prefilter.is_empty() {
            return None;
        }
        let view = if rule.view.is_joined() {
            &mut joined
        } else {
            &mut norm
        };
        for branch in &rule.required_literal_masks {
            view.union(branch.last()?);
        }
    }
    Some((norm, joined))
}

pub fn attach_required_literal_filter(rules: &mut [CompiledRule]) -> Option<RequiredLiteralFilter> {
    let literals = required_literal_list(rules)?;
    let automaton = LiteralAutomaton::new(&literals)?;
    let mut terminals = vec![LiteralSet::default(); automaton.len()];
    let mut numbers = HashMap::with_capacity(literals.len());
    for (number, literal) in literals.iter().enumerate() {
        terminals[automaton.terminal(literal)].add(number);
        numbers.insert(literal.clone(), number);
    }
    let mut outputs = vec![LiteralSet::default(); automaton.len()];
    for (state, output) in outputs.iter_mut().enumerate() {
        let mut current = state;
        loop {
            output.union(&terminals[current]);
            if current == 0 {
                break;
            }
            current = automaton.fail(current);
        }
    }
    for rule in rules.iter_mut() {
        rule.required_literal_masks = rule
            .literal_branches()
            .into_iter()
            .map(|branch| {
                branch
                    .iter()
                    .map(|group| group_mask(group, &numbers))
                    .collect()
            })
            .collect();
    }
    Some(RequiredLiteralFilter {
        automaton,
        outputs,
        segment_masks: segment_masks(rules),
    })
}
