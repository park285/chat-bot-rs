use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::SystemTime;

use chatbot_inbox::Outcome;
use chatbot_session::SessionPlan;
use chatbot_state::storage::draw_context::{Scope, record::RecordMeta};
use chatbot_state::storage::webhook_inbox::CommandEffect;
use tokio::time::Instant;

use super::{execution_partition::ExecutionPartition, transport::IncomingMessage};
use crate::mentions::{self, IncomingMentionTarget};

const GRAFTED_THREAD_SCOPE: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboundThread<'a> {
    pub thread_id: Option<&'a str>,
    pub scope: i64,
}

impl<'a> OutboundThread<'a> {
    pub const fn thread_id_str(self) -> &'a str {
        match self.thread_id {
            Some(id) => id,
            None => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyTarget<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
    pub sender_name: &'a str,
    pub canonical_message_id: &'a str,
    pub thread_id: &'a str,
}

pub trait ReplyAddress: Sync {
    fn reply_target(&self) -> ReplyTarget<'_>;
}

impl ReplyAddress for ReplyTarget<'_> {
    fn reply_target(&self) -> ReplyTarget<'_> {
        *self
    }
}

impl ReplyAddress for MessageContext {
    fn reply_target(&self) -> ReplyTarget<'_> {
        ReplyTarget {
            room_id: &self.room_id,
            user_id: &self.user_id,
            sender_name: &self.sender_name,
            canonical_message_id: &self.canonical_message_id,
            thread_id: self
                .outbound_thread()
                .map_or("", OutboundThread::thread_id_str),
        }
    }
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageContext {
    pub room_id: String,
    pub thread_id: String,
    pub active_session_id: String,
    pub session_plan: Option<SessionPlan>,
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
    pub inbox_claim: Option<Arc<chatbot_state::storage::webhook_inbox::EffectClaim>>,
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
    pub async fn record_generation_rejection(&self) {
        if let Some(claim) = &self.inbox_claim
            && let Err(error) = claim
                .provider_rejected(super::finalization::Finalization::deadline())
                .await
        {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "provider_rejection_unconfirmed"
            );
        }
    }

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

    pub fn with_scope(room_id: &str, thread_id: &str, user_id: &str) -> Self {
        Self {
            room_id: room_id.trim().to_owned(),
            thread_id: thread_id.trim().to_owned(),
            active_session_id: String::new(),
            session_plan: None,
            session_origin_thread_id: None,
            thread_scope: 0,
            observed_thread_id: String::new(),
            chat_log_id: String::new(),
            room_type: String::new(),
            room_link_id: None,
            user_id: user_id.trim().to_owned(),
            sender_name: String::new(),
            mentions: Vec::new(),
            canonical_message_id: String::new(),
            source_created_at_ms: None,
            inbox_claim: None,
            inbox_admitted_at: None,
            processing_started_at: None,
            question_progress_eligible: false,
            thread_quote_prompt: false,
            own_question_prompt: None,
            thread_replies: None,
            persona_id: None,
            execution_partition: None,
            thread_from_chat_log_graft: false,
        }
    }

    pub fn from_incoming(message: &IncomingMessage) -> Self {
        let thread_id = message.thread_id.trim();
        let mut context = Self {
            thread_scope: message.thread_scope.max(0),
            observed_thread_id: thread_id.to_owned(),
            chat_log_id: message.chat_log_id.trim().to_owned(),
            room_type: message.room_type.trim().to_owned(),
            room_link_id: Self::trimmed_non_empty(&message.room_link_id),
            sender_name: message.sender_name.trim().to_owned(),
            mentions: mentions::normalized_targets(&message.mentions),
            canonical_message_id: message.canonical_message_id.trim().to_owned(),
            source_created_at_ms: Self::positive_ms(message.source_created_at_ms),
            inbox_admitted_at: message.inbox_admitted_at,
            processing_started_at: message.processing_started_at,
            execution_partition: message.execution_partition.clone(),
            ..Self::with_scope(&message.room_id, thread_id, &message.user_id)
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

    pub fn outbound_thread(&self) -> Option<OutboundThread<'_>> {
        if self.thread_replies == Some(false) {
            None
        } else {
            let trimmed = self.thread_id.trim();
            Some(OutboundThread {
                thread_id: (!trimmed.is_empty()).then_some(trimmed),
                scope: self.thread_scope,
            })
        }
    }

    pub fn session_thread_key(&self) -> Option<&str> {
        if self.thread_from_chat_log_graft {
            return None;
        }
        let trimmed = self.thread_id.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    pub fn is_open_chat(&self) -> bool {
        chatbot_platform::irisroute::is_open_chat(&self.room_type, self.room_link_id.as_deref())
    }
}

pub struct ReplyReceipt {
    pub canonical_message_id: String,
    pub room_id: String,
    pub user_id: String,
    pub claim: Option<Arc<chatbot_state::storage::webhook_inbox::EffectClaim>>,
}

impl From<&MessageContext> for ReplyReceipt {
    fn from(meta: &MessageContext) -> Self {
        Self {
            canonical_message_id: meta.canonical_message_id.clone(),
            room_id: meta.room_id.clone(),
            user_id: meta.user_id.clone(),
            claim: meta.inbox_claim.clone(),
        }
    }
}

impl From<&MessageContext> for RecordMeta {
    fn from(meta: &MessageContext) -> Self {
        Self {
            room_id: meta.room_id.clone(),
            thread_id: meta.thread_id.clone(),
            thread_scope: meta.thread_scope,
            observed_thread_id: meta.observed_thread_id.clone(),
            chat_log_id: meta.chat_log_id.clone(),
            room_type: meta.room_type.clone(),
            room_link_id: meta.room_link_id.clone().unwrap_or_default(),
            user_id: meta.user_id.clone(),
        }
    }
}

impl<'a> From<&'a MessageContext> for Scope<'a> {
    fn from(meta: &'a MessageContext) -> Self {
        Self {
            room_id: &meta.room_id,
            user_id: &meta.user_id,
            observed_thread_id: &meta.observed_thread_id,
            thread_id: &meta.thread_id,
            chat_log_id: &meta.chat_log_id,
            open: meta.is_open_chat(),
        }
    }
}

impl MessageContext {
    pub async fn begin_effect(&self, effect: CommandEffect, deadline: Option<Instant>) -> bool {
        let Some(claim) = self.inbox_claim.as_ref() else {
            return true;
        };
        if let Err(error) = claim
            .begin(&self.canonical_message_id, effect, deadline)
            .await
        {
            tracing::warn!(
                ?effect,
                error = &error as &(dyn std::error::Error + 'static),
                "command_effect_not_started"
            );
            return false;
        }
        true
    }

    pub async fn confirm_image(&self) -> Outcome {
        if let Some(claim) = &self.inbox_claim
            && let Err(error) = claim.confirm_image().await
        {
            tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %self.room_id, "command_image_confirmation_failed");
            return Outcome::Unknown;
        }
        Outcome::Success
    }

    pub async fn not_sent(&self, effect: CommandEffect) -> Outcome {
        if let Some(claim) = self.inbox_claim.as_ref()
            && let Err(error) = claim.not_sent(effect).await
        {
            tracing::warn!(
                ?effect,
                error = &error as &(dyn std::error::Error + 'static),
                "command_effect_release_failed"
            );
            return Outcome::Unknown;
        }
        Outcome::Failed
    }
}
