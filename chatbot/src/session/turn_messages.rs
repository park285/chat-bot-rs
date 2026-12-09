use super::memoryv2::memtypes::{Role, Timestamp};
use crate::ai::{self, Message};
use crate::prompt::{ContextTitle, untrusted_context_message};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub role: Role,
    pub content: String,
    pub created_at: Timestamp,
    pub persona: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub summary: String,
    pub turns: Vec<Turn>,
}

pub fn normalize_turn_messages(turns: &[Turn]) -> Vec<Message> {
    normalize_turn_messages_for_persona(turns, None)
}

fn normalize_turn_messages_for_persona(
    turns: &[Turn],
    active_persona: Option<&str>,
) -> Vec<Message> {
    turns
        .iter()
        .filter(|turn| !turn.content.trim().is_empty())
        .map(|turn| {
            let role = match turn.role {
                Role::Assistant => ai::Role::Assistant,
                Role::User => ai::Role::User,
            };
            let content = match (turn.role, active_persona, turn.persona.as_deref()) {
                (Role::Assistant, Some(active), Some(previous))
                    if !previous.is_empty() && previous != active =>
                {
                    format!("[previous_persona: {previous}]\n{}", turn.content)
                }
                _ => turn.content.clone(),
            };
            Message::new(role, content)
        })
        .collect()
}

pub fn context_messages(session: &Session, title: ContextTitle) -> Vec<Message> {
    build_context_messages(session, title, None)
}

pub fn context_messages_for_persona(
    session: &Session,
    title: ContextTitle,
    active_persona: &str,
) -> Vec<Message> {
    build_context_messages(session, title, Some(active_persona))
}

fn build_context_messages(
    session: &Session,
    title: ContextTitle,
    active_persona: Option<&str>,
) -> Vec<Message> {
    let summary = session.summary.trim();
    let mut messages: Vec<Message> = if summary.is_empty() {
        Vec::new()
    } else {
        untrusted_context_message(title, summary)
            .into_iter()
            .collect()
    };
    messages.extend(normalize_turn_messages_for_persona(
        &session.turns,
        active_persona,
    ));
    messages
}
