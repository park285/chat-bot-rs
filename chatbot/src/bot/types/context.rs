use std::num::NonZeroU64;
use std::time::SystemTime;

use iris_client::webhook::OPEN_CHAT_ROOM_TYPE_PREFIX;

use super::{ExecutionPartition, IncomingMentionTarget, IncomingMessage};
use crate::bot::mentions;

const GRAFTED_THREAD_SCOPE: i64 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageContext {
    pub room_id: String,
    pub thread_id: String,
    pub active_session_id: String,
    pub session_origin_thread_id: Option<String>,
    pub thread_scope: i64,
    pub observed_thread_id: String,
    pub chat_log_id: String,
    pub room_type: String,
    pub room_link_id: Option<String>,
    pub user_id: String,
    pub sender_name: String,
    pub mentions: Vec<IncomingMentionTarget>,
    pub canonical_message_id: String,
    pub source_created_at_ms: Option<NonZeroU64>,
    pub inbox_admitted_at: Option<SystemTime>,
    pub processing_started_at: Option<SystemTime>,
    pub question_progress_eligible: bool,
    pub thread_quote_prompt: bool,
    pub own_question_prompt: Option<String>,
    pub thread_replies: Option<bool>,
    pub persona_id: Option<String>,
    pub execution_partition: Option<ExecutionPartition>,
    pub thread_from_chat_log_graft: bool,
}

impl MessageContext {
    pub fn trimmed_non_empty(value: &str) -> Option<String> {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    pub const fn positive_ms(raw: i64) -> Option<NonZeroU64> {
        if raw <= 0 {
            return None;
        }
        NonZeroU64::new(raw.cast_unsigned())
    }

    pub fn from_incoming(message: &IncomingMessage) -> Self {
        let thread_id = message.thread_id.trim();
        let mut context = Self {
            room_id: message.room_id.trim().to_owned(),
            user_id: message.user_id.trim().to_owned(),
            chat_log_id: message.chat_log_id.trim().to_owned(),
            room_type: message.room_type.trim().to_owned(),
            room_link_id: Self::trimmed_non_empty(&message.room_link_id),
            thread_id: thread_id.to_owned(),
            observed_thread_id: thread_id.to_owned(),
            sender_name: message.sender_name.trim().to_owned(),
            mentions: mentions::normalized_targets(&message.mentions),
            canonical_message_id: message.canonical_message_id.trim().to_owned(),
            source_created_at_ms: Self::positive_ms(message.source_created_at_ms),
            inbox_admitted_at: message.inbox_admitted_at,
            processing_started_at: message.processing_started_at,
            execution_partition: message.execution_partition.clone(),
            thread_scope: message.thread_scope.max(0),
            ..Self::default()
        };
        context.graft_thread_from_chat_log();
        context
    }

    fn graft_thread_from_chat_log(&mut self) {
        if !self.thread_id.is_empty() || self.chat_log_id.is_empty() {
            return;
        }
        self.thread_id.clone_from(&self.chat_log_id);
        self.thread_from_chat_log_graft = true;
        if self.thread_scope == 0 {
            self.thread_scope = GRAFTED_THREAD_SCOPE;
        }
    }

    pub fn outbound_thread(&self) -> (&str, i64) {
        if self.thread_replies == Some(false) {
            return ("", 0);
        }
        (self.thread_id.trim(), self.thread_scope)
    }

    pub fn session_thread_key(&self) -> &str {
        if self.thread_from_chat_log_graft {
            return "";
        }
        self.thread_id.trim()
    }

    pub fn is_open_chat(&self) -> bool {
        let room_type = self.room_type.trim();
        let open_room_type = room_type.chars().next().is_some_and(|first| {
            OPEN_CHAT_ROOM_TYPE_PREFIX.starts_with(first.to_ascii_uppercase())
        });
        open_room_type
            || self
                .room_link_id
                .as_deref()
                .is_some_and(|link| !link.trim().is_empty())
    }
}
