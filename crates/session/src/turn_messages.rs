use chatbot_provider::ai;
use chatbot_provider::ai::Message;

use super::memoryv2::memtypes::{RecentMeta, Role, Snapshot, Timestamp};
use crate::prompt::{ContextTitle, untrusted_context_message};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub role: Role,
    pub content: String,
    pub created_at: Timestamp,
    pub persona: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionRevision {
    summary_version: i64,
    turn_seq: i64,
    recent_turns: i64,
    updated_at: Timestamp,
}

impl SessionRevision {
    pub(super) const fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self::new(&snapshot.recent_meta, snapshot.state_meta.summary_version)
    }
    pub(super) const fn new(meta: &RecentMeta, summary_version: i64) -> Self {
        Self {
            summary_version,
            turn_seq: meta.turn_seq,
            recent_turns: meta.recent_turns_exact,
            updated_at: meta.updated_at,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub revision: SessionRevision,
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
