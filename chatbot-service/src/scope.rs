use std::future::Future;
use std::sync::OnceLock;

use chatbot_features::types::{Handoff, HandoffGuard, MessageContext};
use chatbot_state::inbox::{Outcome, Processing};
use tokio::time::Instant;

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
