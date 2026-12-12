use std::future::Future;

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
