use std::future::Future;
use std::time::Duration;

use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{JobOutcome, MessageContext};
use chatbot_inbox::Outcome;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage;

use super::reply::Replies;

const GENERATION_FAILED_KEY: &str = "bot.errors.generation_failed";

pub trait ReplyLedger: Sync {
    type Error: std::error::Error + Send + 'static;

    fn has_reply(
        &self,
        meta: &MessageContext,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;
}

impl ReplyLedger for usage::Repository {
    type Error = usage::Error;

    async fn has_reply(&self, meta: &MessageContext) -> Result<bool, usage::Error> {
        self.has_reply(&meta.canonical_message_id).await
    }
}

pub struct FailureNotice<'a, T, L> {
    pub replies: &'a Replies<T>,
    pub ledger: &'a L,
    pub cleanup: Duration,
}

impl<T: ReplyTransport, L: ReplyLedger> FailureNotice<'_, T, L> {
    pub async fn finalize(
        &self,
        command_kind: &str,
        meta: &MessageContext,
        outcome: JobOutcome,
    ) -> Outcome {
        tokio::time::timeout(self.cleanup, self.notify(command_kind, meta, outcome))
            .await
            .unwrap_or_else(|_| outcome.into())
    }

    async fn notify(
        &self,
        command_kind: &str,
        meta: &MessageContext,
        outcome: JobOutcome,
    ) -> Outcome {
        match self.ledger.has_reply(meta).await {
            Ok(false) => {}
            Ok(true) => return outcome.into(),
            Err(error) => {
                tracing::warn!(
                    command_kind,
                    room = %meta.room_id,
                    error = &error as &(dyn std::error::Error + 'static),
                    "command_timeout_reply_lookup_failed"
                );
                return outcome.into();
            }
        }
        let sent = self
            .replies
            .send_message(
                meta,
                GENERATION_FAILED_KEY,
                "send_command_timeout_message_failed",
            )
            .await;
        if !sent {
            return outcome.into();
        }
        tracing::warn!(
            command_kind,
            outcome = outcome.into_str(),
            room = %meta.room_id,
            user_id = %log_ref(&meta.user_id),
            "command_timeout_finalized"
        );
        Outcome::Permanent
    }
}
