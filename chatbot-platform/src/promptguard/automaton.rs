use std::collections::VecDeque;

use crate::guardtext::normalize_ascii_byte_replacement;

pub const MAX_AUTOMATON_NODES: usize = 2048;
const OUTPUT: u16 = 1 << 15;
const STATE_MASK: u16 = OUTPUT - 1;

#[derive(Clone, Debug)]
struct AutomatonNode {
    next: [u16; 256],
    fail: u16,
    output: bool,
}

impl Default for AutomatonNode {
    fn default() -> Self {
        Self {
            next: [0; 256],
            fail: 0,
            output: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LiteralAutomaton {
    nodes: Vec<AutomatonNode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub state: usize,
    pub output: bool,
}

fn child(nodes: &mut Vec<AutomatonNode>, state: usize, byte: u8) -> Option<usize> {
    let next = usize::from(nodes[state].next[usize::from(byte)]);
    if next != 0 {
        return Some(next);
    }
    if nodes.len() >= MAX_AUTOMATON_NODES {
        return None;
    }
    nodes.push(AutomatonNode::default());
    let created = nodes.len() - 1;
    nodes[state].next[usize::from(byte)] = u16::try_from(created).ok()?;
    Some(created)
}

impl LiteralAutomaton {
    pub fn new(literals: &[String]) -> Option<Self> {
        let mut nodes = vec![AutomatonNode::default()];
        for literal in literals {
            let mut state = 0;
            for &byte in literal.as_bytes() {
                state = child(&mut nodes, state, byte)?;
            }
            nodes[state].output = true;
        }
        build_failure_transitions(&mut nodes);
        encode_output_transitions(&mut nodes);
        Some(Self { nodes })
    }

    pub const fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn step(&self, state: usize, byte: u8) -> Step {
        let transition = self.nodes[state].next[usize::from(byte)];
        Step {
            state: usize::from(transition & STATE_MASK),
            output: transition & OUTPUT != 0,
        }
    }

    pub fn fail(&self, state: usize) -> usize {
        usize::from(self.nodes[state].fail)
    }

    pub fn terminal(&self, literal: &str) -> usize {
        literal
            .bytes()
            .fold(0, |state, byte| self.step(state, byte).state)
    }

    pub fn matches(&self, text: &[u8]) -> bool {
        self.feed(&mut 0, text)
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

    pub fn matches_normalized_ascii(&self, text: &[u8]) -> Option<bool> {
        let mut state = 0;
        let mut pending_space = false;
        let mut wrote = false;
        for &byte in text {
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

fn build_failure_transitions(nodes: &mut [AutomatonNode]) {
    let mut queue: VecDeque<usize> = nodes[0]
        .next
        .iter()
        .filter(|&&child| child != 0)
        .map(|&child| usize::from(child))
        .collect();
    while let Some(state) = queue.pop_front() {
        let failure = usize::from(nodes[state].fail);
        for byte in 0..256 {
            let child = usize::from(nodes[state].next[byte]);
            let target = nodes[failure].next[byte];
            if child == 0 {
                nodes[state].next[byte] = target;
                continue;
            }
            nodes[child].fail = target;
            if nodes[usize::from(target)].output {
                nodes[child].output = true;
            }
            queue.push_back(child);
        }
    }
}

fn encode_output_transitions(nodes: &mut [AutomatonNode]) {
    let outputs: Vec<bool> = nodes.iter().map(|node| node.output).collect();
    for node in nodes {
        for transition in &mut node.next {
            if outputs[usize::from(*transition)] {
                *transition |= OUTPUT;
            }
        }
    }
}
