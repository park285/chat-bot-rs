#[cfg(test)]
mod tests;

use std::fmt;

use super::message::{Message, Role};

const APPLICATION_INVARIANTS_LABEL: &str = "[APPLICATION INVARIANTS]";
const DEVELOPER_INSTRUCTIONS_LABEL: &str = "[DEVELOPER INSTRUCTIONS]";
const SECTION_SEPARATOR: &str = "\n\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructionProfile {
    OpenAi,
    System,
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

pub fn adapt_instruction_messages(
    messages: &[Message],
    profile: InstructionProfile,
) -> Result<Vec<Message>, SequenceError> {
    adapt_with_history(messages, profile, Message::clone)
}

pub(super) fn adapt_with_history(
    messages: &[Message],
    profile: InstructionProfile,
    history: fn(&Message) -> Message,
) -> Result<Vec<Message>, SequenceError> {
    let role = match profile {
        InstructionProfile::OpenAi => Role::Developer,
        InstructionProfile::System => Role::System,
    };
    let mut adapted = Vec::with_capacity(messages.len());
    let mut phase = Phase::Invariant;
    for (index, message) in messages.iter().enumerate() {
        let (target, label) = match message.role {
            Role::System => (Phase::Invariant, APPLICATION_INVARIANTS_LABEL),
            Role::Developer => (Phase::Developer, DEVELOPER_INSTRUCTIONS_LABEL),
            Role::User | Role::Assistant => {
                phase = Phase::History;
                adapted.push(history(message));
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
        let first = phase != target || adapted.is_empty();
        phase = target;
        if !first
            && let Some(previous) = adapted.last_mut()
            && !previous.cache_breakpoint
        {
            previous.content.push_str(SECTION_SEPARATOR);
            previous.content.push_str(&message.content);
            previous.cache_breakpoint = message.cache_breakpoint;
            continue;
        }
        let content = if first {
            format!("{label}\n{}", message.content)
        } else {
            message.content.clone()
        };
        adapted.push(Message {
            role,
            content,
            cache_breakpoint: message.cache_breakpoint,
        });
    }
    Ok(adapted)
}

const fn violation(target: Phase, phase: Phase) -> SequenceViolation {
    match (target, phase) {
        (Phase::Invariant, Phase::Developer) => SequenceViolation::InvariantAfterDeveloper,
        (Phase::Invariant, _) => SequenceViolation::InvariantAfterHistory,
        _ => SequenceViolation::DeveloperAfterHistory,
    }
}
