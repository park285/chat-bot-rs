use std::collections::HashMap;

use crate::guardtext::{is_wordish, normalize_view};
use chatbot_platform::plaintext;

use super::automaton::{LiteralAutomaton, MAX_AUTOMATON_NODES};
use super::rulepack::CompiledRule;

const WORDS: usize = MAX_AUTOMATON_NODES / 64;

type States = [u64; WORDS];

#[derive(Debug)]
struct ProofAutomaton {
    automaton: LiteralAutomaton,
    branches: Vec<Vec<Vec<usize>>>,
    owners: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct DecodeLiteralFilter {
    inner: Option<ProofAutomaton>,
}

pub fn proof_word_text(text: &str) -> String {
    text.chars().filter(|&value| is_wordish(value)).collect()
}

type Branches = Vec<Vec<Vec<String>>>;

fn projected_branches(rule: &CompiledRule) -> Option<Branches> {
    let branches: Vec<&Vec<Vec<String>>> = if rule.required_literal_branches.is_empty() {
        vec![&rule.required_literal_groups]
    } else {
        rule.required_literal_branches.iter().collect()
    };
    branches
        .into_iter()
        .map(|branch| {
            let groups: Vec<Vec<String>> = branch
                .iter()
                .filter_map(|group| projected_group(group))
                .collect();
            (!groups.is_empty()).then_some(groups)
        })
        .collect()
}

fn projected_group(group: &[String]) -> Option<Vec<String>> {
    let projected: Vec<String> = group
        .iter()
        .map(|literal| proof_word_text(literal))
        .collect();
    (!projected.is_empty() && projected.iter().all(|word| !word.is_empty())).then_some(projected)
}

impl DecodeLiteralFilter {
    pub fn compile(rules: &[CompiledRule]) -> Self {
        let mut literals = Vec::new();
        let mut branches = Vec::new();
        let mut owners = Vec::new();
        for (index, rule) in rules.iter().enumerate() {
            let Some(rule_branches) = projected_branches(rule) else {
                return Self::default();
            };
            for groups in rule_branches {
                literals.extend(groups.iter().flatten().cloned());
                branches.push(groups);
                owners.push(index);
            }
        }
        literals.sort();
        literals.dedup();
        let automaton = (!literals.is_empty())
            .then(|| LiteralAutomaton::new(&literals))
            .flatten();
        let Some(automaton) = automaton else {
            return Self::default();
        };
        let branches: Vec<Vec<Vec<usize>>> = branches
            .iter()
            .map(|groups| {
                groups
                    .iter()
                    .map(|group| {
                        group
                            .iter()
                            .map(|literal| automaton.terminal(literal))
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Self {
            inner: Some(ProofAutomaton {
                automaton,
                branches,
                owners,
            }),
        }
    }

    pub const fn is_active(&self) -> bool {
        self.inner.is_some()
    }

    pub const fn proof(&self) -> LiteralProof<'_> {
        let mut states = [0; WORDS];
        states[0] = 1;
        LiteralProof {
            filter: self,
            states,
            matched: [0; WORDS],
        }
    }
}

pub type ProofWords = HashMap<String, (String, Option<String>)>;

fn reading_words(text: &str) -> (String, Option<String>) {
    let mut normalized = normalize_view(text);
    let mut alternate = None;
    if text
        .bytes()
        .any(|byte| !byte.is_ascii() || byte.is_ascii_uppercase())
    {
        let lower = plaintext::lower(text);
        if lower != text {
            let lower_normalized = normalize_view(&lower);
            if lower_normalized != normalized {
                alternate = Some(lower_normalized);
            }
        }
    }
    normalized.retain(is_wordish);
    if let Some(word) = &mut alternate {
        word.retain(is_wordish);
    }
    (normalized, alternate)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProofStates(States);

#[derive(Clone, Copy, Debug)]
pub struct ProofStep {
    states: States,
    matched: States,
}

pub struct LiteralProof<'f> {
    filter: &'f DecodeLiteralFilter,
    states: States,
    matched: States,
}

impl LiteralProof<'_> {
    pub fn visit(&mut self, readings: &[&str], mut words: Option<&mut ProofWords>) {
        let Some(inner) = self.filter.inner.as_ref() else {
            return;
        };
        if let [only] = readings
            && only.as_bytes().iter().all(u8::is_ascii_whitespace)
        {
            return;
        }
        let mut next = [0; WORDS];
        for &reading in readings {
            let uncached;
            let (normalized, alternate) = if let Some(cache) = words.as_deref_mut() {
                match cache.get(reading) {
                    Some(projected) => projected,
                    None => cache
                        .entry(reading.to_owned())
                        .or_insert_with(|| reading_words(reading)),
                }
            } else {
                uncached = reading_words(reading);
                &uncached
            };
            self.advance(&inner.automaton, normalized, &mut next);
            if let Some(word) = alternate {
                self.advance(&inner.automaton, word, &mut next);
            }
        }
        self.states = next;
    }

    pub const fn states(&self) -> ProofStates {
        ProofStates(self.states)
    }

    pub fn step(&mut self, readings: &[&str], words: &mut ProofWords) -> ProofStep {
        let before = std::mem::replace(&mut self.matched, [0; WORDS]);
        self.visit(readings, Some(words));
        let step = ProofStep {
            states: self.states,
            matched: self.matched,
        };
        self.matched = before;
        self.apply(&step);
        step
    }

    pub fn apply(&mut self, step: &ProofStep) {
        self.states = step.states;
        for (matched, added) in self.matched.iter_mut().zip(step.matched) {
            *matched |= added;
        }
    }

    fn group_matched(&self, group: &[usize]) -> bool {
        group
            .iter()
            .any(|&state| self.matched[state / 64] & (1 << (state % 64)) != 0)
    }

    fn branch_matched(&self, groups: &[Vec<usize>]) -> bool {
        groups.iter().all(|group| self.group_matched(group))
    }

    pub fn may_contribute(&self) -> bool {
        if self.matched == [0; WORDS] {
            return false;
        }
        self.filter.inner.as_ref().is_some_and(|inner| {
            inner
                .branches
                .iter()
                .any(|groups| self.branch_matched(groups))
        })
    }

    pub fn rule_may_contribute(&self, rule: usize) -> bool {
        let Some(inner) = self.filter.inner.as_ref() else {
            return true;
        };
        inner
            .owners
            .iter()
            .zip(&inner.branches)
            .any(|(&owner, groups)| owner == rule && self.branch_matched(groups))
    }
}

impl LiteralProof<'_> {
    fn advance(&mut self, automaton: &LiteralAutomaton, text: &str, next: &mut States) {
        for (word_index, &word) in self.states.iter().enumerate() {
            let mut word = word;
            while word != 0 {
                let start = word_index * 64 + word.trailing_zeros() as usize;
                word &= word - 1;
                let state = walk_text(automaton, start, text, &mut self.matched);
                next[state / 64] |= 1 << (state % 64);
            }
        }
    }
}

fn walk_text(
    automaton: &LiteralAutomaton,
    mut state: usize,
    text: &str,
    matched: &mut States,
) -> usize {
    for byte in text.bytes() {
        let step = automaton.step(state, byte);
        state = step.state;
        if step.output {
            record_matches(automaton, state, matched);
        }
    }
    state
}

fn record_matches(automaton: &LiteralAutomaton, mut state: usize, matched: &mut States) {
    while state != 0 {
        matched[state / 64] |= 1 << (state % 64);
        state = automaton.fail(state);
    }
}
