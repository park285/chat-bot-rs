use crate::bot::irisreply::ReplyTransport;
use crate::bot::longtext::{EventReader, Resolver, is_candidate};
use crate::bot::service::command::ReplyLedger;
use crate::bot::service::reply::Replies;
use crate::bot::types::{IncomingMessage, MessageContext, ReplyPolicy};
use crate::inbox::Outcome;

use super::preferences::Preferences;

const UNAVAILABLE_KEY: &str = "bot.errors.long_text_unavailable";
const ERROR_PHASE: &str = "long-text-error";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restored {
    Unchanged,
    Text(String),
    Failed(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandShape {
    pub question: bool,
    pub thread_preference: bool,
}

pub struct LongText<'a, T, E, L> {
    pub replies: &'a Replies<T>,
    pub resolver: &'a Resolver<E>,
    pub ledger: &'a L,
    pub preferences: &'a Preferences,
}

impl<T: ReplyTransport, E: EventReader, L: ReplyLedger> LongText<'_, T, E, L> {
    pub async fn restore(
        &self,
        message: &IncomingMessage,
        meta: &mut MessageContext,
        shape: CommandShape,
    ) -> Restored {
        if !is_candidate(message) {
            return Restored::Unchanged;
        }
        match self.resolver.resolve(message).await {
            Ok(text) if text == message.text => Restored::Unchanged,
            Ok(text) => {
                tracing::info!(
                    preview_chars = message.text.chars().count(),
                    full_chars = text.chars().count(),
                    "long_text_restored"
                );
                Restored::Text(text)
            }
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "long_text_restore_failed"
                );
                Restored::Failed(self.fail(meta, shape).await)
            }
        }
    }

    async fn fail(&self, meta: &mut MessageContext, shape: CommandShape) -> Outcome {
        if shape.question && !matches!(self.ledger.has_reply(meta).await, Ok(false)) {
            return Outcome::Failed;
        }
        self.preferences
            .load(meta, shape.thread_preference, false)
            .await;
        let message = self.replies.message(UNAVAILABLE_KEY, &[]);
        let sent = self.replies.send_reply(meta, &message, ERROR_PHASE).await;
        let policy = ReplyPolicy {
            request_phase: ERROR_PHASE,
            ..ReplyPolicy::new("send_long_text_error_failed")
        };
        self.replies.settle(sent, meta, policy);
        Outcome::Permanent
    }
}
