use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{JobOutcome, MessageContext};
use chatbot_features::usage;
use chatbot_platform::digest::log_ref;
use chatbot_state::inbox::Outcome;

use super::reply::Replies;

const GENERATION_FAILED_KEY: &str = "bot.errors.generation_failed";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Progress {
    #[default]
    Idle,
    SideEffect,
    ReplyStage,
}

#[derive(Debug, Default)]
struct Recorded {
    progress: Progress,
    reported: Outcome,
    receipts: Vec<tokio::sync::oneshot::Receiver<Outcome>>,
    cleanup_timeout: Option<Duration>,
}

#[derive(Clone, Debug, Default)]
pub struct CommandStage(Arc<Mutex<Recorded>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    Settled(Outcome),
    FailedBeforeWork,
}

impl CommandStage {
    pub(super) fn with_cleanup_timeout(timeout: Duration) -> Self {
        Self(Arc::new(Mutex::new(Recorded {
            cleanup_timeout: Some(timeout),
            ..Recorded::default()
        })))
    }

    fn recorded(&self) -> MutexGuard<'_, Recorded> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn advance(&self, progress: Progress) {
        let mut recorded = self.recorded();
        recorded.progress = recorded.progress.max(progress);
    }

    pub fn mark_side_effect(&self) {
        self.advance(Progress::SideEffect);
    }

    pub fn mark_reply_stage(&self) {
        self.advance(Progress::ReplyStage);
    }

    pub fn report(&self, outcome: Outcome) {
        let mut recorded = self.recorded();
        recorded.reported = recorded.reported.combine(outcome);
    }

    pub(super) fn defer_receipt(
        &self,
        receipt: tokio::sync::oneshot::Receiver<Outcome>,
    ) -> Option<Duration> {
        let mut recorded = self.recorded();
        recorded.receipts.push(receipt);
        recorded.cleanup_timeout
    }

    pub(super) async fn join_receipts(&self) {
        let receipts = std::mem::take(&mut self.recorded().receipts);
        for receipt in receipts {
            self.report(receipt.await.unwrap_or(Outcome::Unknown));
        }
    }

    pub fn reported(&self) -> Outcome {
        self.recorded().reported
    }

    pub fn settle(&self, outcome: JobOutcome) -> Settlement {
        let recorded = self.recorded();
        let settled = match (outcome, recorded.progress) {
            (JobOutcome::Timeout | JobOutcome::Panic, Progress::Idle) => {
                return Settlement::FailedBeforeWork;
            }
            (JobOutcome::Timeout, Progress::SideEffect) => Outcome::Unknown,
            (outcome, _) => outcome.into(),
        };
        Settlement::Settled(settled.combine(recorded.reported))
    }
}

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
            outcome = outcome.as_str(),
            room = %meta.room_id,
            user_id = %log_ref(&meta.user_id),
            "command_timeout_finalized"
        );
        Outcome::Permanent
    }
}
