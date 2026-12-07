use thiserror::Error;

use super::llm::{InstructionProfile, SequenceError, adapt_instruction_messages};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    System,
    Developer,
    User,
    Assistant,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Developer => "developer",
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub cache_breakpoint: bool,
}

impl Message {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            cache_breakpoint: false,
        }
    }

    #[must_use]
    pub const fn cached(mut self) -> Self {
        self.cache_breakpoint = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub system: Option<Message>,
    pub turns: Vec<Message>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ConversationError {
    #[error("adapt shared instruction messages")]
    Instructions(#[source] SequenceError),
    #[error("conversation has no user or assistant message")]
    NoTurns,
    #[error("conversation must end with a user message")]
    EndsWithAssistant,
}

pub fn single_system_conversation(messages: &[Message]) -> Result<Conversation, ConversationError> {
    let adapted = adapt_instruction_messages(messages, InstructionProfile::SingleSystem)
        .map_err(ConversationError::Instructions)?;
    let mut system = None;
    let mut turns = Vec::with_capacity(adapted.len());
    for message in adapted {
        let content = message.content.trim();
        if content.is_empty() {
            continue;
        }
        let trimmed = Message {
            role: message.role,
            content: content.to_owned(),
            cache_breakpoint: message.cache_breakpoint,
        };
        if message.role == Role::System {
            system = Some(trimmed);
        } else {
            turns.push(trimmed);
        }
    }
    match turns.last() {
        None => Err(ConversationError::NoTurns),
        Some(last) if last.role != Role::User => Err(ConversationError::EndsWithAssistant),
        Some(_) => Ok(Conversation { system, turns }),
    }
}
