use std::cell::Cell;
use std::future::Future;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use chatbot_commands::answer::progress::sending_notice;
use chatbot_features::types::{Handoff, HandoffGuard, MessageContext};
use chatbot_inbox::{Outcome, Processing};
use tokio::time::Instant;

use super::command::CommandStage;

#[derive(Clone, Debug)]
pub enum Attribution {
    Message(Processing),
    Job(CommandStage),
}

#[derive(Default)]
struct UnstagedNotice(Cell<Option<Attribution>>);

impl Drop for UnstagedNotice {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            owner.record(Outcome::Unknown);
        }
    }
}

tokio::task_local! {
    static CURRENT: Attribution;
    static NOTICE: UnstagedNotice;
}

impl Attribution {
    pub async fn scope<F: Future>(self, future: F) -> F::Output {
        NOTICE
            .scope(UnstagedNotice::default(), CURRENT.scope(self, future))
            .await
    }

    pub(super) fn defer_notice(
        deadline: Instant,
    ) -> Option<(Instant, tokio::sync::oneshot::Sender<Outcome>)> {
        let owner = NOTICE.try_with(|notice| notice.0.take()).ok()??;
        Some(owner.register_receipt(deadline))
    }

    fn record_reply(&self, outcome: Outcome) {
        if !sending_notice() {
            self.record(outcome);
            return;
        }
        if matches!(outcome, Outcome::Success | Outcome::Unknown)
            && let Self::Job(stage) = self
        {
            stage.mark_side_effect();
        }
        if outcome == Outcome::Unknown {
            tracing::warn!(
                delivery_outcome = "unknown",
                "question_progress_unconfirmed"
            );
            if NOTICE
                .try_with(|notice| notice.0.set(Some(self.clone())))
                .is_err()
            {
                self.record(Outcome::Unknown);
            }
        }
    }

    pub fn report(outcome: Outcome) {
        if CURRENT.try_with(|current| current.record(outcome)).is_err() {
            tracing::error!(
                outcome = outcome.as_str(),
                "processing_outcome_unattributed"
            );
        }
    }

    fn register_receipt(
        &self,
        deadline: Instant,
    ) -> (Instant, tokio::sync::oneshot::Sender<Outcome>) {
        let (send, receive) = tokio::sync::oneshot::channel();
        let timeout = match self {
            Self::Message(processing) => {
                processing.defer(receive);
                processing.cleanup_timeout()
            }
            Self::Job(stage) => stage.defer_receipt(receive),
        };
        let deadline = timeout
            .and_then(|budget| Instant::now().checked_add(budget))
            .map_or(deadline, |until| deadline.min(until));
        (deadline, send)
    }

    pub(super) fn defer_receipt(
        deadline: Instant,
    ) -> (Instant, Option<tokio::sync::oneshot::Sender<Outcome>>) {
        CURRENT
            .try_with(|current| {
                let (deadline, send) = current.register_receipt(deadline);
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

pub struct ReplyAttempt {
    owner: Option<Attribution>,
    armed: AtomicBool,
}

impl ReplyAttempt {
    pub fn start() -> Self {
        if !sending_notice() {
            Attribution::reply_stage_started();
        }
        Self {
            owner: CURRENT.try_with(Clone::clone).ok(),
            armed: AtomicBool::new(true),
        }
    }

    pub fn disarm(mut self) {
        self.owner = None;
    }

    pub fn finish(mut self, outcome: Outcome) {
        if let Some(attribution) = self.owner.take() {
            attribution.record_reply(outcome);
        }
    }
}

impl Drop for ReplyAttempt {
    fn drop(&mut self) {
        if *self.armed.get_mut()
            && let Some(attribution) = self.owner.take()
        {
            attribution.record_reply(Outcome::Unknown);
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
            let _ = CURRENT.try_with(|current| current.record_reply(outcome));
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
            self.issued
                .get_or_init(ReplyAttempt::start)
                .armed
                .store(true, Ordering::Relaxed);
            true
        })
    }

    fn retrying_unsent(&self) {
        if sending_notice()
            && let Some(attempt) = self.issued.get()
        {
            attempt.armed.store(false, Ordering::Relaxed);
        }
    }
}
