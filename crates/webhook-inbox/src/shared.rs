use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use chatbot_observability::analytics::Recorder;
use chatbot_platform::workerbudget::{WorkerHandle, start_workers};
use thiserror::Error as DeriveError;
use tokio::sync::{Notify, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use workercontract::{Counters, ExecutorTracker, QueueSampler, QueueValues};

use super::dispatch::DispatchGate;
use super::ledger::Ledger;
use super::settings::Settings;
use chatbot_state::storage::webhook_inbox::{Error, InboxPolicy, Repository};

pub const WORKER_KIND: &str = "webhook_inbox";

const MAX_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(30);

type ReadyFuture = Pin<Box<dyn Future<Output = Result<QueueValues, Error>> + Send>>;
type ReadySource = Box<dyn Fn() -> ReadyFuture + Send + Sync>;

pub struct Shared {
    pub(super) repo: Arc<Repository>,
    pub(super) analytics: Arc<dyn Recorder>,
    pub(super) settings: Settings,
    pub(super) dispatch_ready: Arc<DispatchGate>,
    pub(super) policy: InboxPolicy,
    pub(super) loops: CancellationToken,
    pub(super) jobs: CancellationToken,
    pub(super) forced: CancellationToken,
    pub(super) releases: TaskTracker,
    pub(super) release_failed: OnceLock<()>,
    pub(super) tasks: TaskTracker,
    pub(super) settlements: TaskTracker,
    pub(super) wake: Notify,
    pub(super) workers: Semaphore,
    pub(super) finalizers: Semaphore,
    pub(super) capacity: Capacity,
    pub(super) executor: Arc<ExecutorTracker>,
    pub(super) totals: Counters,
    pub(super) failure: OnceLock<String>,
    pub(super) failed: CancellationToken,
    pub(super) sampler: QueueSampler<ReadySource>,
    ledger: Mutex<Ledger>,
    running: Mutex<Option<WorkerHandle>>,
}

#[derive(Debug, Default)]
pub struct Capacity {
    pub(super) queued: AtomicUsize,
    pub(super) reserved: AtomicUsize,
}

impl Capacity {
    pub(super) fn available(&self, settings: &Settings) -> usize {
        let queue = settings
            .queue_size
            .saturating_sub(self.queued.load(Ordering::Acquire));
        let finalize = settings
            .finalize_capacity
            .saturating_sub(self.reserved.load(Ordering::Acquire));
        queue.min(finalize)
    }
}

impl Shared {
    pub(super) fn new(
        repo: Arc<Repository>,
        analytics: Arc<dyn Recorder>,
        settings: Settings,
        parent: &CancellationToken,
        dispatch_ready: Arc<DispatchGate>,
    ) -> Arc<Self> {
        Arc::new(Self {
            dispatch_ready,
            policy: repo.policy(),
            sampler: QueueSampler::new(ready_source(&repo)),
            repo,
            analytics,
            loops: parent.child_token(),
            jobs: CancellationToken::new(),
            forced: CancellationToken::new(),
            releases: TaskTracker::new(),
            release_failed: OnceLock::new(),
            tasks: TaskTracker::new(),
            settlements: TaskTracker::new(),
            wake: Notify::new(),
            workers: Semaphore::new(permits(settings.workers)),
            finalizers: Semaphore::new(permits(settings.finalize_concurrency)),
            capacity: Capacity::default(),
            executor: Arc::new(ExecutorTracker::default()),
            totals: Counters::default(),
            failure: OnceLock::new(),
            failed: CancellationToken::new(),
            ledger: Mutex::default(),
            running: Mutex::default(),
            settings,
        })
    }

    pub(super) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn quiet(&self, error: &Error) -> bool {
        error.is_interrupted() || (error.is_closed() && self.jobs.is_cancelled())
    }

    pub(super) fn maintenance_interval(&self) -> Duration {
        MAX_MAINTENANCE_INTERVAL.min(self.policy.lease / 3)
    }

    pub(super) fn start_workers(&self) {
        *self.running() = Some(start_workers(&self.executor, count(self.settings.workers)));
    }

    fn running(&self) -> MutexGuard<'_, Option<WorkerHandle>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn fail(&self, name: &str) {
        if self
            .failure
            .set(format!("required inbox loop exited: {name}"))
            .is_ok()
        {
            self.loops.cancel();
            self.failed.cancel();
        }
    }

    pub(super) async fn release_buffered(&self, deadline: Instant) -> Result<(), ReleaseError> {
        self.loops.cancel();
        self.releases.close();
        tokio::time::timeout_at(deadline, self.releases.wait())
            .await
            .map_err(|_| ReleaseError::Deadline {
                pending: self.releases.len(),
            })?;
        if self.forced.is_cancelled() || self.release_failed.get().is_some() {
            return Err(ReleaseError::Settlement);
        }
        Ok(())
    }

    pub(super) async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        self.loops.cancel();
        self.jobs.cancel();
        self.tasks.close();
        drop(self.running().take());
        let waited = tokio::time::timeout_at(deadline, self.tasks.wait()).await;
        if waited.is_err() {
            self.forced.cancel();
        }
        waited.map_err(|_| CloseError::Deadline {
            pending: self.tasks.len(),
        })?;
        if self.release_failed.get().is_some() {
            return Err(CloseError::Settlement);
        }
        Ok(())
    }

    pub(super) async fn settled(&self, deadline: Instant) -> Result<(), CloseError> {
        self.settlements.close();
        tokio::time::timeout_at(deadline, self.settlements.wait())
            .await
            .map_err(|_| CloseError::Deadline {
                pending: self.settlements.len(),
            })
    }
}

pub async fn sample(shared: Arc<Shared>) {
    tokio::select! {
        biased;
        () = shared.loops.cancelled() => {}
        () = shared.sampler.run() => {}
    }
}

pub fn deadline_after(budget: Duration) -> Option<Instant> {
    Instant::now().checked_add(budget)
}

pub fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn permits(count: usize) -> usize {
    count.min(Semaphore::MAX_PERMITS)
}

fn ready_source(repo: &Arc<Repository>) -> ReadySource {
    let repo = Arc::clone(repo);
    Box::new(move || {
        let repo = Arc::clone(&repo);
        Box::pin(async move {
            let ready = repo.ready_snapshot().await?;
            Ok(QueueValues {
                depth: count(ready.depth),
                oldest_queued_age: ready.oldest_age,
            })
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
pub enum ReleaseError {
    #[error("deadline passed with {pending} buffered claims or polls still pending")]
    Deadline { pending: usize },
    #[error("failed to settle buffered webhook claims")]
    Settlement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
pub enum CloseError {
    #[error("close webhook inbox runtime: deadline passed with {pending} tasks still running")]
    Deadline { pending: usize },
    #[error("failed to settle buffered webhook claims")]
    Settlement,
}

impl CloseError {
    pub const fn pending(&self) -> usize {
        match self {
            Self::Deadline { pending } => *pending,
            Self::Settlement => 0,
        }
    }
}
