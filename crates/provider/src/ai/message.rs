use thiserror::Error;

use super::llm::{InstructionProfile, SequenceError, adapt_with_history};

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
    pub system: Vec<Message>,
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

const PADDING_CHUNK: usize = 32;
const PADDING_BLOCK: usize = 16 * PADDING_CHUNK;

fn whitespace(block: &[u8; PADDING_CHUNK]) -> bool {
    block.map(|byte| matches!(byte, b' ' | b'\t'..=b'\r')) == [true; PADDING_CHUNK]
}

fn repeated_padding<'a>(mut blocks: impl Iterator<Item = &'a [u8; PADDING_BLOCK]>) -> usize {
    let Some(first) = blocks.next() else {
        return 0;
    };
    if !first.as_chunks().0.iter().all(whitespace) {
        return 0;
    }
    (1 + blocks.take_while(|block| *block == first).count()) * PADDING_BLOCK
}

fn trim_turn(text: &str) -> &str {
    if text.len() < PADDING_CHUNK {
        return text.trim();
    }
    let bytes = text.as_bytes();
    let start = repeated_padding(bytes.as_chunks().0.iter());
    let end = bytes.len() - repeated_padding(bytes[start..].as_rchunks().1.iter().rev());
    let text = &text[start..end];
    let head = text
        .as_bytes()
        .as_chunks()
        .0
        .iter()
        .take_while(|block| whitespace(block))
        .count();
    let text = &text[head * PADDING_CHUNK..];
    let tail = text
        .as_bytes()
        .as_rchunks()
        .1
        .iter()
        .rev()
        .take_while(|block| whitespace(block))
        .count();
    text[..text.len() - tail * PADDING_CHUNK]
        .trim_ascii()
        .trim()
}

pub fn system_conversation(messages: &[Message]) -> Result<Conversation, ConversationError> {
    let mut turns = adapt_with_history(messages, InstructionProfile::System, |message| Message {
        content: trim_turn(&message.content).to_owned(),
        ..*message
    })
    .map_err(ConversationError::Instructions)?;
    let instructions = turns.partition_point(|message| message.role == Role::System);
    let system = turns
        .drain(..instructions)
        .map(|message| {
            let trimmed = message.content.trim();
            if trimmed.len() == message.content.len() {
                message
            } else {
                Message {
                    content: trimmed.to_owned(),
                    ..message
                }
            }
        })
        .collect();
    turns.retain(|message| !message.content.is_empty());
    match turns.last() {
        None => Err(ConversationError::NoTurns),
        Some(last) if last.role != Role::User => Err(ConversationError::EndsWithAssistant),
        Some(_) => Ok(Conversation { system, turns }),
    }
}
