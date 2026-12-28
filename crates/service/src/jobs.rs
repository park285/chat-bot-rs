use std::future::Future;
use std::time::Duration;

use chatbot_emoticon::parse::CommandKind;
use chatbot_features::types::{ChildJob, ExecutionLane, JobOutcome, JobRuntime, MessageContext};
use chatbot_inbox::{Outcome, Processing};
use chatbot_observability::{Event, Metrics};
use chatbot_platform::digest::log_ref;

use crate::command::Settlement;
use crate::failure::FailureNotice;
use crate::scope::Attribution;

use super::assembly::Service;
use super::core::Handle;
use super::ports::Ports;

pub const ASK: &str = CommandKind::Ask.into_str();
pub const STOCK: &str = CommandKind::Stock.into_str();

pub struct CommandJob<G, F> {
    pub kind: &'static str,
    pub timeout: Duration,
    pub lock: G,
    pub run: F,
}

impl<P: Ports> Service<P> {
    pub async fn submit_command<G, F, Fut>(
        &self,
        processing: &Processing,
        meta: &MessageContext,
        job: CommandJob<G, F>,
    ) -> bool
    where
        G: Send + 'static,
        F: FnOnce(Self, MessageContext) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let CommandJob {
            kind,
            timeout,
            lock,
            run,
        } = job;
        if timeout.is_zero() {
            return false;
        }
        let service = self.clone();
        let settler = self.clone();
        let child = ChildJob {
            kind,
            timeout,
            max_queue_age: self.handle.options.command.max_queue_age,
            paid_work: None,
            run: Box::new(move |meta| Box::pin(service.paid_run(meta, run))),
            settle: Box::new(move |meta, outcome| {
                Box::pin(async move {
                    let settled = settler.handle.finalize_command(&meta, kind, outcome).await;
                    drop(lock);
                    settled
                })
            }),
        };
        self.handle.enqueue(processing, meta, child).await
    }

    async fn paid_run<F, Fut>(self, meta: MessageContext, run: F)
    where
        F: FnOnce(Self, MessageContext) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let paid = self
            .handle
            .acquire_paid_work(&meta, ExecutionLane::Standard)
            .await;
        if let Some(paid) = paid {
            run(self, meta).await;
            drop(paid);
        }
    }
}

impl<P: Ports> Handle<P> {
    pub async fn finalize_command(
        &self,
        meta: &MessageContext,
        kind: &'static str,
        outcome: JobOutcome,
    ) -> Outcome {
        if outcome == JobOutcome::Rejected {
            observe_command_queue_full(self.replies.metrics(), kind, meta);
        }
        let stage = Attribution::stage().unwrap_or_default();
        match stage.settle(outcome) {
            Settlement::Settled(settled) => settled,
            Settlement::FailedBeforeWork => {
                let notice = FailureNotice {
                    replies: self.replies.as_ref(),
                    ledger: &self.usage,
                    cleanup: notice_budget(self.options.command.cleanup_timeout),
                };
                notice.finalize(kind, meta, outcome).await
            }
        }
    }
}

pub fn notice_budget(cleanup: Duration) -> Duration {
    cleanup.saturating_sub(cleanup / 5)
}

pub fn observe_command_queue_full(metrics: &Metrics, kind: &str, meta: &MessageContext) {
    metrics.count(Event::CommandQueueFull);
    tracing::warn!(command_kind = kind, room = %meta.room_id, user_id = %log_ref(&meta.user_id), "command_queue_full");
}
