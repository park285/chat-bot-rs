use std::future::Future;
use std::sync::OnceLock;

use tokio::time::Instant;

use crate::bot::types::{Handoff, HandoffGuard, MessageContext};
use crate::storage::webhook_inbox::CommandEffect;

use crate::inbox::{Outcome, Processing};

use super::command::CommandStage;

#[derive(Clone, Debug)]
pub enum Attribution {
    Message(Processing),
    Job(CommandStage),
}

tokio::task_local! {
    static CURRENT: Attribution;
}

impl Attribution {
    pub async fn scope<F: Future>(self, future: F) -> F::Output {
        CURRENT.scope(self, future).await
    }

    pub fn report(outcome: Outcome) {
        if CURRENT.try_with(|current| current.record(outcome)).is_err() {
            tracing::error!(
                outcome = outcome.as_str(),
                "processing_outcome_unattributed"
            );
        }
    }

    pub(super) fn defer_receipt(
        deadline: Instant,
    ) -> (Instant, Option<tokio::sync::oneshot::Sender<Outcome>>) {
        CURRENT
            .try_with(|current| {
                let (send, receive) = tokio::sync::oneshot::channel();
                let timeout = match current {
                    Self::Message(processing) => {
                        processing.defer(receive);
                        processing.cleanup_timeout()
                    }
                    Self::Job(stage) => stage.defer_receipt(receive),
                };
                let deadline = timeout
                    .and_then(|budget| Instant::now().checked_add(budget))
                    .map_or(deadline, |until| deadline.min(until));
                (deadline, Some(send))
            })
            .unwrap_or((deadline, None))
    }

    pub fn stage() -> Option<CommandStage> {
        CURRENT
            .try_with(|current| match current {
                Self::Job(stage) => Some(stage.clone()),
                Self::Message(_) => None,
            })
            .ok()
            .flatten()
    }

    pub fn reply_stage_started() {
        CURRENT
            .try_with(|current| {
                if let Self::Job(stage) = current {
                    stage.mark_reply_stage();
                }
            })
            .ok();
    }

    pub fn side_effect_started() {
        CURRENT
            .try_with(|current| {
                if let Self::Job(stage) = current {
                    stage.mark_side_effect();
                }
            })
            .ok();
    }

    fn record(&self, outcome: Outcome) {
        match self {
            Self::Message(processing) => processing.report(outcome),
            Self::Job(stage) => stage.report(outcome),
        }
    }
}

pub struct ReplyAttempt(Option<Attribution>);

impl ReplyAttempt {
    pub fn start() -> Self {
        Attribution::reply_stage_started();
        Self(CURRENT.try_with(Clone::clone).ok())
    }

    pub fn disarm(mut self) {
        self.0 = None;
    }

    pub fn finish(mut self, outcome: Outcome) {
        if let Some(attribution) = self.0.take() {
            attribution.record(outcome);
        }
    }
}

impl Drop for ReplyAttempt {
    fn drop(&mut self) {
        if let Some(attribution) = self.0.take() {
            attribution.record(Outcome::Unknown);
        }
    }
}

pub(super) struct ReplyGuard<'a> {
    owner: Option<&'a dyn HandoffGuard>,
    issued: OnceLock<ReplyAttempt>,
}

impl<'a> ReplyGuard<'a> {
    pub(super) const fn pending(owner: Option<&'a dyn HandoffGuard>) -> Self {
        Self {
            owner,
            issued: OnceLock::new(),
        }
    }

    pub(super) fn committed(meta: &'a MessageContext) -> Self {
        Self {
            owner: Some(meta),
            issued: OnceLock::from(ReplyAttempt::start()),
        }
    }

    pub(super) fn handoff<T>(&self, command: T) -> Handoff<'_, T> {
        Handoff {
            command,
            guard: Some(self),
        }
    }

    pub(super) fn disarm(self) {
        if let Some(attempt) = self.issued.into_inner() {
            attempt.disarm();
        }
    }

    pub(super) fn finish(self, outcome: Outcome) {
        if let Some(attempt) = self.issued.into_inner() {
            attempt.finish(outcome);
        } else {
            let _ = CURRENT.try_with(|current| current.record(outcome));
        }
    }
}

impl HandoffGuard for ReplyGuard<'_> {
    fn permits(&self) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async {
            if let Some(owner) = self.owner
                && !owner.permits().await
            {
                return false;
            }
            self.issued.get_or_init(ReplyAttempt::start);
            true
        })
    }
}

impl MessageContext {
    pub(super) async fn begin_effect(
        &self,
        effect: CommandEffect,
        deadline: Option<Instant>,
    ) -> bool {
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

    pub(super) async fn confirm_image(&self) -> Outcome {
        if let Some(claim) = &self.inbox_claim
            && let Err(error) = claim.confirm_image().await
        {
            tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %self.room_id, "command_image_confirmation_failed");
            return Outcome::Unknown;
        }
        Outcome::Success
    }

    pub(super) async fn not_sent(&self, effect: CommandEffect) -> Outcome {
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
