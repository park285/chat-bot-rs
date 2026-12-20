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
    turn_messages(turns, None).collect()
}

fn turn_messages<'a>(
    turns: &'a [Turn],
    active_persona: Option<&'a str>,
) -> impl DoubleEndedIterator<Item = Message> + 'a {
    turns
        .iter()
        .filter(|turn| !turn.content.trim().is_empty())
        .map(move |turn| {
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
}

pub fn context_messages(session: &Session, title: ContextTitle) -> Vec<Message> {
    context_iter(session, title, None).collect()
}

pub fn recent_context_messages(
    session: &Session,
    title: ContextTitle,
    limit: usize,
) -> Vec<Message> {
    let mut messages: Vec<_> = context_iter(session, title, None)
        .rev()
        .take(limit)
        .collect();
    messages.reverse();
    messages
}

pub fn context_messages_for_persona(
    session: &Session,
    title: ContextTitle,
    active_persona: &str,
) -> Vec<Message> {
    context_iter(session, title, Some(active_persona)).collect()
}

fn context_iter<'a>(
    session: &'a Session,
    title: ContextTitle,
    active_persona: Option<&'a str>,
) -> impl DoubleEndedIterator<Item = Message> + 'a {
    std::iter::once_with(move || untrusted_context_message(title, session.summary.trim()))
        .flatten()
        .chain(turn_messages(&session.turns, active_persona))
}
