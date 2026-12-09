use std::time::Duration;

use thiserror::Error;
use tokio::time::Instant;

use super::memory::Memory;
use crate::ai::TokenUsage;
use crate::bot::types::MessageContext;
use crate::bot::usage::{StoredReply, Tokens};
use crate::platform::digest::log_ref;
use crate::platform::observability::{Event, Metrics};
use crate::session::{Exchange, SessionError, StoreError, TurnApplication};

#[derive(Clone, Copy, Debug)]
pub struct Turn<'a> {
    pub prompt: &'a str,
    pub answer: &'a str,
    pub usage: TokenUsage,
    pub model: &'a str,
    pub persona: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
    pub session_id: &'a str,
    pub idempotency_key: &'a str,
}

impl<'a> Target<'a> {
    pub fn of_context(context: &'a MessageContext) -> Self {
        Self {
            room_id: &context.room_id,
            user_id: &context.user_id,
            session_id: &context.active_session_id,
            idempotency_key: context.canonical_message_id.trim(),
        }
    }

    pub fn of_reply(stored: &'a StoredReply) -> Self {
        let reply = &stored.reply;
        Self {
            room_id: &reply.room_id,
            user_id: &reply.user_id,
            session_id: stored
                .reply
                .content
                .answer()
                .map_or("", |answer| answer.active_session_id.as_str()),
            idempotency_key: reply.canonical_message_id.trim(),
        }
    }
}

#[derive(Debug, Error)]
pub enum CleanupError {
    #[error("session idempotency cleanup key is required")]
    KeyRequired,
    #[error("remove managed answer session idempotency marker")]
    Remove(#[source] StoreError),
    #[error("remove managed answer session idempotency marker: deadline exceeded")]
    Deadline,
}

#[derive(Debug, Error)]
enum AppendError {
    #[error("append managed answer session idempotently")]
    Store(#[source] StoreError),
    #[error("append managed answer session idempotently: deadline exceeded")]
    Deadline,
}

#[derive(Debug, Error)]
enum TurnCountError {
    #[error("increment answer session turn count idempotently")]
    Apply(#[source] SessionError),
    #[error("increment answer session turn count idempotently: deadline exceeded")]
    Deadline,
    #[error("increment answer session turn count idempotently: session is missing")]
    SessionMissing,
}

pub fn stored_usage(tokens: Tokens) -> TokenUsage {
    let column = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
    TokenUsage {
        input: column(tokens.input),
        output: column(tokens.output),
        total: column(tokens.total),
        cached_input: column(tokens.cached_input),
        reasoning_output: column(tokens.reasoning_output),
        ..TokenUsage::default()
    }
}

pub struct Finalizer<'a, M> {
    pub memory: &'a M,
    pub metrics: &'a Metrics,
    pub append_timeout: Duration,
}

impl<M: Memory> Finalizer<'_, M> {
    pub async fn finalize(&self, target: Target<'_>, turn: Turn<'_>) -> bool {
        if target.idempotency_key.is_empty() {
            self.metrics.count(Event::BotSessionAppendFailure);
            tracing::warn!(reason = "missing idempotency key", "session_append_failed");
            return false;
        }
        let deadline = Instant::now() + self.append_timeout;
        if let Err(error) = self.append(target, turn, deadline).await {
            self.metrics.count(Event::BotSessionAppendFailure);
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "session_append_failed"
            );
            return false;
        }
        if let Err(error) = self.count_turn(target, turn.prompt, deadline).await {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                session_ref = %log_ref(target.session_id),
                "session_metadata_incr_failed"
            );
            return false;
        }
        true
    }

    async fn append(
        &self,
        target: Target<'_>,
        turn: Turn<'_>,
        deadline: Instant,
    ) -> Result<(), AppendError> {
        let exchange = Exchange {
            session_id: target.session_id,
            room_id: target.room_id,
            user_id: target.user_id,
            prompt: turn.prompt,
            answer: turn.answer,
            usage: turn.usage,
            model: turn.model,
            idempotency_key: target.idempotency_key,
            persona: turn.persona,
        };
        tokio::time::timeout_at(deadline, self.memory.append(&exchange, deadline))
            .await
            .map_err(|_| AppendError::Deadline)?
            .map_err(AppendError::Store)
    }

    async fn count_turn(
        &self,
        target: Target<'_>,
        prompt: &str,
        deadline: Instant,
    ) -> Result<(), TurnCountError> {
        let application = TurnApplication {
            session_id: target.session_id,
            canonical_message_id: target.idempotency_key,
            preview: prompt,
        };
        let applied =
            tokio::time::timeout_at(deadline, self.memory.count_turn(application, deadline))
                .await
                .map_err(|_| TurnCountError::Deadline)?
                .map_err(TurnCountError::Apply)?;
        if applied.session_found {
            Ok(())
        } else {
            Err(TurnCountError::SessionMissing)
        }
    }

    pub async fn cleanup(&self, stored: &StoredReply) -> Result<(), CleanupError> {
        let target = Target::of_reply(stored);
        if target.idempotency_key.is_empty() {
            return Err(CleanupError::KeyRequired);
        }
        let deadline = Instant::now() + self.append_timeout;
        tokio::time::timeout_at(
            deadline,
            self.memory
                .remove_applied(target.session_id, target.idempotency_key, deadline),
        )
        .await
        .map_err(|_| CleanupError::Deadline)?
        .map_err(CleanupError::Remove)
    }
}
