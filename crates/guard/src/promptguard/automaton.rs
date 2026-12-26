use std::collections::VecDeque;

use crate::guardtext::normalize_ascii_byte_replacement;

pub const MAX_AUTOMATON_NODES: usize = 2048;
const OUTPUT: u16 = 1 << 15;
const STATE_MASK: u16 = OUTPUT - 1;

type Transitions = [u16; 256];

#[derive(Clone, Debug, Default)]
pub struct LiteralAutomaton {
    next: Vec<Transitions>,
    fail: Vec<u16>,
    pub(super) overlap_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub state: usize,
    pub output: bool,
}

fn child(rows: &mut Vec<Transitions>, state: usize, byte: u8) -> Option<usize> {
    let next = usize::from(rows[state][usize::from(byte)]);
    if next != 0 {
        return Some(next);
    }
    let created = rows.len();
    if created >= MAX_AUTOMATON_NODES {
        return None;
    }
    rows.push([0; 256]);
    rows[state][usize::from(byte)] = u16::try_from(created).ok()?;
    Some(created)
}

impl LiteralAutomaton {
    pub fn new(literals: &[String]) -> Option<Self> {
        let mut next = vec![[0; 256]];
        let mut outputs = vec![false];
        for literal in literals {
            let mut state = 0;
            for &byte in literal.as_bytes() {
                state = child(&mut next, state, byte)?;
            }
            outputs.resize(next.len(), false);
            outputs[state] = true;
        }
        let mut fail = vec![0; next.len()];
        build_failure_transitions(&mut next, &mut fail, &mut outputs);
        for transition in next.as_flattened_mut() {
            if outputs[usize::from(*transition)] {
                *transition |= OUTPUT;
            }
        }
        let overlap_bytes = literals
            .iter()
            .map(String::len)
            .max()
            .unwrap_or(0)
            .saturating_sub(1);
        Some(Self {
            next,
            fail,
            overlap_bytes,
        })
    }

    pub const fn len(&self) -> usize {
        self.next.len()
    }

    pub fn step(&self, state: usize, byte: u8) -> Step {
        let transition = self.next[state][usize::from(byte)];
        Step {
            state: usize::from(transition & STATE_MASK),
            output: transition & OUTPUT != 0,
        }
    }

    pub fn fail(&self, state: usize) -> usize {
        usize::from(self.fail[state])
    }

    pub fn terminal(&self, literal: &str) -> usize {
        literal
            .bytes()
            .fold(0, |state, byte| self.step(state, byte).state)
    }

    pub fn matches(&self, parts: &[&str]) -> bool {
        if let [text] = parts {
            return self.any_output(text, |_| true);
        }
        let mut state = 0;
        parts
            .iter()
            .any(|part| self.feed(&mut state, part.as_bytes()))
    }

    pub fn any_output(&self, text: &str, accept: impl FnMut(usize) -> bool) -> bool {
        if text.len() <= self.overlap_bytes * 2 {
            self.scan_lanes::<1>(text.as_bytes(), accept)
        } else {
            self.scan_lanes::<4>(text.as_bytes(), accept)
        }
    }

    fn scan_lanes<const LANES: usize>(
        &self,
        bytes: &[u8],
        mut accept: impl FnMut(usize) -> bool,
    ) -> bool {
        let stride = bytes.len().saturating_sub(self.overlap_bytes) / LANES;
        let mut states = [0; LANES];
        for offset in 0..bytes.len() - (LANES - 1) * stride {
            for (lane, state) in states.iter_mut().enumerate() {
                let step = self.step(*state, bytes[offset + lane * stride]);
                *state = step.state;
                if step.output && accept(*state) {
                    return true;
                }
            }
        }
        false
    }

    fn feed<'b>(&self, state: &mut usize, bytes: impl IntoIterator<Item = &'b u8>) -> bool {
        for &byte in bytes {
            let step = self.step(*state, byte);
            if step.output {
                return true;
            }
            *state = step.state;
        }
        false
    }

    pub fn matches_normalized_ascii(&self, text: impl Iterator<Item = u8>) -> Option<bool> {
        let mut state = 0;
        let mut pending_space = false;
        let mut wrote = false;
        for byte in text {
            let replacement = normalize_ascii_byte_replacement(byte)?;
            if replacement.is_empty() {
                continue;
            }
            if replacement == " " {
                pending_space = wrote;
                continue;
            }
            let space = if pending_space { " " } else { "" };
            pending_space = false;
            if self.feed(
                &mut state,
                space.as_bytes().iter().chain(replacement.as_bytes()),
            ) {
                return Some(true);
            }
            wrote = true;
        }
        Some(false)
    }
}

fn build_failure_transitions(next: &mut [Transitions], fail: &mut [u16], outputs: &mut [bool]) {
    let mut queue: VecDeque<usize> = next[0]
        .iter()
        .filter(|&&child| child != 0)
        .map(|&child| usize::from(child))
        .collect();
    while let Some(state) = queue.pop_front() {
        let failure = usize::from(fail[state]);
        for byte in 0..256 {
            let child = usize::from(next[state][byte]);
            let target = next[failure][byte];
            if child == 0 {
                next[state][byte] = target;
                continue;
            }
            fail[child] = target;
            outputs[child] |= outputs[usize::from(target)];
            queue.push_back(child);
        }
    }
}
