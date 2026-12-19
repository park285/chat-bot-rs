mod admission;
mod consume;
mod diagnostics;
mod item;
mod ledger;
mod maintain;
mod outcome;
mod processing;
mod settings;
mod settle;
mod shared;
mod supervise;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use chatbot_observability::analytics::Recorder;
use iris_client::webhook::{Admission, BoxError, Message, MessageAdmitter};
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;
use workercontract::{ExecutorSnapshot, QueueSnapshot, WorkerTotals};

use chatbot_state::storage::webhook_inbox::Repository;

pub use admission::AdmitFailure;
pub use diagnostics::{Diagnostics, TransitionLabel};
pub use outcome::Outcome;
pub use processing::{Dispatcher, Job, Processing, ProcessingTiming};
pub use settings::{Settings, StartError};
pub use shared::CloseError;

use shared::Shared;
pub use shared::WORKER_KIND;
use supervise::Loop;
pub use supervise::panic_message;

pub struct Parts<D> {
    pub repo: Arc<Repository>,
    pub dispatcher: Arc<D>,
    pub analytics: Arc<dyn Recorder>,
}

#[derive(Clone)]
pub struct Inbox {
    shared: Arc<Shared>,
}

impl Inbox {
    pub fn start<D: Dispatcher>(
        parts: Parts<D>,
        settings: Settings,
        parent: &CancellationToken,
    ) -> Result<Self, StartError> {
        let Parts {
            repo,
            dispatcher,
            analytics,
        } = parts;
        settings.validate(repo.policy())?;
        let shared = Shared::new(repo, analytics, settings, parent);
        shared.start_workers();
        let consumer = consume::run(Arc::clone(&shared), dispatcher);
        supervise::spawn(&shared, Loop::Consumer, consumer);
        supervise::spawn(
            &shared,
            Loop::Maintenance,
            maintain::run(Arc::clone(&shared)),
        );
        supervise::spawn(&shared, Loop::Sampler, shared::sample(Arc::clone(&shared)));
        Ok(Self { shared })
    }

    pub async fn failed(&self) {
        self.shared.failed.cancelled().await;
    }

    pub fn failure(&self) -> Option<String> {
        self.shared.failure.get().cloned()
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        self.shared.close(deadline).await
    }

    pub async fn settled(&self, deadline: Instant) -> Result<(), CloseError> {
        self.shared.settled(deadline).await
    }

    pub fn diagnostics(&self) -> Diagnostics {
        self.shared.diagnostics()
    }

    pub fn queue_snapshot(&self) -> QueueSnapshot {
        self.shared.sampler.latest()
    }

    pub fn executor_snapshot(&self) -> ExecutorSnapshot {
        self.shared.executor.snapshot(std::time::Instant::now())
    }

    pub fn totals(&self) -> WorkerTotals {
        self.shared.totals.snapshot()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail(&self, name: &str) {
        self.shared.fail(name);
    }
}

impl MessageAdmitter for Inbox {
    fn admit_message(
        &self,
        message: &Message,
        body: &Bytes,
    ) -> impl Future<Output = Result<Admission, BoxError>> + Send {
        self.shared.admit(message, body)
    }
}
