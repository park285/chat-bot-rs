#[cfg(test)]
mod tests;

use std::fmt;

use super::{Message, Role};
use crate::platform::plaintext;

const APPLICATION_INVARIANTS_LABEL: &str = "[APPLICATION INVARIANTS]";
const DEVELOPER_INSTRUCTIONS_LABEL: &str = "[DEVELOPER INSTRUCTIONS]";
const SINGLE_DEVELOPER_MODEL_PREFIX: &str = "grok-";
const SECTION_SEPARATOR: &str = "\n\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructionProfile {
    OpenAi,
    SingleDeveloper,
    SingleSystem,
}

pub fn instruction_profile_for_model(model: &str) -> InstructionProfile {
    if plaintext::lower(model.trim()).starts_with(SINGLE_DEVELOPER_MODEL_PREFIX) {
        InstructionProfile::SingleDeveloper
    } else {
        InstructionProfile::OpenAi
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SequenceViolation {
    InvariantAfterDeveloper,
    InvariantAfterHistory,
    DeveloperAfterHistory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceError {
    pub index: usize,
    pub violation: SequenceViolation,
}

impl fmt::Display for SequenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (instruction, predecessor) = match self.violation {
            SequenceViolation::InvariantAfterDeveloper => ("invariant", "developer"),
            SequenceViolation::InvariantAfterHistory => ("invariant", "history"),
            SequenceViolation::DeveloperAfterHistory => ("developer", "history"),
        };
        write!(
            formatter,
            "llm: invalid instruction sequence: {instruction} at index {} follows {predecessor}",
            self.index
        )
    }
}

impl std::error::Error for SequenceError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OutputError {
    #[error("llm: openai empty output")]
    Empty,
    #[error("llm: openai refusal output")]
    Refusal,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Invariant,
    Developer,
    History,
}

struct Part<'a> {
    content: &'a str,
    cache_breakpoint: bool,
}

#[derive(Default)]
struct Layers<'a> {
    invariants: Vec<Part<'a>>,
    developers: Vec<Part<'a>>,
    history: Vec<Message>,
}

pub fn adapt_instruction_messages(
    messages: &[Message],
    profile: InstructionProfile,
) -> Result<Vec<Message>, SequenceError> {
    let layers = split_layers(messages)?;
    let mut adapted = Vec::with_capacity(layers.history.len() + 2);
    match profile {
        InstructionProfile::OpenAi => {
            push_segments(
                &mut adapted,
                APPLICATION_INVARIANTS_LABEL,
                &layers.invariants,
            );
            push_segments(
                &mut adapted,
                DEVELOPER_INSTRUCTIONS_LABEL,
                &layers.developers,
            );
        }
        InstructionProfile::SingleDeveloper => {
            push_flattened(&mut adapted, Role::Developer, &layers);
        }
        InstructionProfile::SingleSystem => push_flattened(&mut adapted, Role::System, &layers),
    }
    adapted.extend(layers.history);
    Ok(adapted)
}

fn split_layers(messages: &[Message]) -> Result<Layers<'_>, SequenceError> {
    let mut layers = Layers::default();
    let mut phase = Phase::Invariant;
    for (index, message) in messages.iter().enumerate() {
        let target = match message.role {
            Role::System => Phase::Invariant,
            Role::Developer => Phase::Developer,
            Role::User | Role::Assistant => {
                phase = Phase::History;
                layers.history.push(message.clone());
                continue;
            }
        };
        if message.content.trim().is_empty() {
            continue;
        }
        if phase > target {
            return Err(SequenceError {
                index,
                violation: violation(target, phase),
            });
        }
        phase = target;
        let part = Part {
            content: &message.content,
            cache_breakpoint: message.cache_breakpoint,
        };
        if target == Phase::Invariant {
            layers.invariants.push(part);
        } else {
            layers.developers.push(part);
        }
    }
    Ok(layers)
}

const fn violation(target: Phase, phase: Phase) -> SequenceViolation {
    match (target, phase) {
        (Phase::Invariant, Phase::Developer) => SequenceViolation::InvariantAfterDeveloper,
        (Phase::Invariant, _) => SequenceViolation::InvariantAfterHistory,
        _ => SequenceViolation::DeveloperAfterHistory,
    }
}

fn push_segments(adapted: &mut Vec<Message>, label: &str, parts: &[Part<'_>]) {
    let mut labeled = false;
    for segment in parts.split_inclusive(|part| part.cache_breakpoint) {
        let cache_breakpoint = segment.last().is_some_and(|part| part.cache_breakpoint);
        let joined = join_parts(segment);
        let content = if labeled {
            joined
        } else {
            labeled = true;
            labeled_instruction(label, &joined)
        };
        adapted.push(Message {
            role: Role::Developer,
            content,
            cache_breakpoint,
        });
    }
}

fn push_flattened(adapted: &mut Vec<Message>, role: Role, layers: &Layers<'_>) {
    let sections: Vec<String> = [
        (APPLICATION_INVARIANTS_LABEL, &layers.invariants),
        (DEVELOPER_INSTRUCTIONS_LABEL, &layers.developers),
    ]
    .into_iter()
    .filter(|(_, parts)| !parts.is_empty())
    .map(|(label, parts)| labeled_instruction(label, &join_parts(parts)))
    .collect();
    if sections.is_empty() {
        return;
    }
    let cache_breakpoint = layers
        .invariants
        .iter()
        .chain(&layers.developers)
        .any(|part| part.cache_breakpoint);
    adapted.push(Message {
        role,
        content: sections.join(SECTION_SEPARATOR),
        cache_breakpoint,
    });
}

fn join_parts(parts: &[Part<'_>]) -> String {
    parts
        .iter()
        .map(|part| part.content)
        .collect::<Vec<_>>()
        .join(SECTION_SEPARATOR)
}

fn labeled_instruction(label: &str, prompt: &str) -> String {
    format!("{label}\n{prompt}")
}
