use std::future::Future;

use tokio::time::Instant;

use crate::bot::types::MessageContext;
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
