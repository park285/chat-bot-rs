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

    fn intersects(&self, mask: &Self) -> bool {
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
}

impl RequiredLiteralFilter {
    pub fn scan(&self, text: &str) -> LiteralSet {
        let mut found = LiteralSet::default();
        let mut state = 0;
        for byte in text.bytes() {
            let step = self.automaton.step(state, byte);
            state = step.state;
            if step.output {
                found.union(&self.outputs[state]);
            }
        }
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

fn new_filter(literals: &[String]) -> Option<(RequiredLiteralFilter, LiteralNumbers)> {
    let automaton = LiteralAutomaton::new(literals)?;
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
    Some((RequiredLiteralFilter { automaton, outputs }, numbers))
}

pub fn attach_required_literal_filter(rules: &mut [CompiledRule]) -> Option<RequiredLiteralFilter> {
    let literals = required_literal_list(rules)?;
    let (filter, numbers) = new_filter(&literals)?;
    for rule in rules.iter_mut() {
        let masks = rule
            .literal_branches()
            .into_iter()
            .map(|branch| {
                branch
                    .iter()
                    .map(|group| group_mask(group, &numbers))
                    .collect()
            })
            .collect();
        rule.required_literal_masks = masks;
    }
    Some(filter)
}
