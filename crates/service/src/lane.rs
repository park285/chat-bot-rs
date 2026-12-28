mod admission;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_platform::workerbudget::{WorkerHandle, start_workers};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tokio_util::task::task_tracker::TaskTrackerToken;
use workercontract::{
    AdmissionResult, AttemptOutcome, Counters, DiscardReason, ExecutorSnapshot, ExecutorTracker,
    QueueSnapshot, QueueValues, SampleTime, WorkerTotals,
};

use admission::{Board, Refusal, Ticket};
use chatbot_features::types::{
    ChildJob, Finalization, JobOutcome, JobRun, JobSettle, MessageContext, PaidWork,
};
use chatbot_inbox::{Outcome, Processing};

use super::command::CommandStage;
use super::scope::Attribution;

pub use admission::SettingsError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneSettings {
    pub workers: usize,
    pub queue_capacity: usize,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("stop {lane} pool: close deadline exceeded")]
pub struct CloseError {
    pub lane: &'static str,
}

#[derive(Clone)]
pub struct Lane(Arc<Shared>);

struct Shared {
    name: &'static str,
    cleanup_timeout: Duration,
    finalize_budget: Duration,
    workers: Arc<Semaphore>,
    finalizers: Arc<Semaphore>,
    board: Mutex<Board>,
    stop: CancellationToken,
    draining: CancellationToken,
    tasks: TaskTracker,
    executor: Arc<ExecutorTracker>,
    running: Mutex<Option<WorkerHandle>>,
    totals: Counters,
}

enum Wait {
    Worker(OwnedSemaphorePermit),
    Stale,
    Shutdown,
}

struct Child {
    kind: &'static str,
    meta: MessageContext,
    paid_work: Option<PaidWork>,
    settle: JobSettle,
    settled: oneshot::Sender<Outcome>,
    recorder: CommandStage,
}

struct Attempt {
    ticket: Ticket,
    timeout: Duration,
    max_queue_age: Duration,
    run: JobRun,
}

#[derive(Clone, Copy)]
enum Finalizer {
    Reserved,
    Caller,
}

struct Settling {
    kind: &'static str,
    outcome: JobOutcome,
}

pub(super) fn finalization_budget(
    timeout: Duration,
    capacity: usize,
    concurrency: usize,
) -> Duration {
    let batches = capacity.div_ceil(concurrency.max(1)).max(1);
    timeout.saturating_mul(u32::try_from(batches).unwrap_or(u32::MAX))
}

impl Lane {
    pub fn start(name: &'static str, settings: LaneSettings) -> Result<Self, SettingsError> {
        settings.validate()?;
        Ok(Self::build(name, settings))
    }

    fn build(name: &'static str, settings: LaneSettings) -> Self {
        let executor = Arc::new(ExecutorTracker::default());
        let running = start_workers(
            &executor,
            u64::try_from(settings.workers).unwrap_or(u64::MAX),
        );
        let stop = CancellationToken::new();
        let draining = stop.child_token();
        Self(Arc::new(Shared {
            name,
            cleanup_timeout: settings.cleanup_timeout,
            finalize_budget: finalization_budget(
                settings.cleanup_timeout,
                settings.finalize_capacity,
                settings.finalize_concurrency,
            ),
            workers: Arc::new(Semaphore::new(settings.workers)),
            finalizers: Arc::new(Semaphore::new(settings.finalize_concurrency)),
            board: Mutex::new(Board::new(settings)),
            stop,
            draining,
            tasks: TaskTracker::new(),
            executor,
            running: Mutex::new(Some(running)),
            totals: Counters::default(),
        }))
    }

    pub async fn submit(
        &self,
        processing: &Processing,
        meta: &MessageContext,
        job: ChildJob,
    ) -> bool {
        let (settled, child) = oneshot::channel();
        processing.defer(child);
        let (admitted, token) = {
            let mut board = self.0.board();
            let admitted = board.admit(Instant::now());
            let token = self.0.tasks.token();
            (admitted, token)
        };
        let ChildJob {
            kind,
            timeout,
            max_queue_age,
            paid_work,
            run,
            settle,
        } = job;
        let child = Child {
            kind,
            meta: meta.clone(),
            paid_work,
            settle,
            settled,
            recorder: CommandStage::with_cleanup_timeout(self.0.cleanup_timeout),
        };
        match admitted {
            Ok(ticket) => {
                self.0.totals.record_admission(AdmissionResult::Accepted);
                let attempt = Attempt {
                    ticket,
                    timeout,
                    max_queue_age,
                    run,
                };
                let shared = Arc::clone(&self.0);
                tokio::spawn(async move {
                    let _token = token;
                    shared.execute(attempt, child).await;
                });
                true
            }
            Err(refusal) => {
                self.0.dispose(run);
                self.reject(refusal, child, token).await;
                false
            }
        }
    }

    async fn reject(&self, refusal: Refusal, child: Child, token: TaskTrackerToken) {
        tracing::warn!(
            kind = child.kind,
            lane = self.0.name,
            reason = refusal.into_str(),
            "managed_worker_job_rejected"
        );
        self.0.totals.record_admission(AdmissionResult::Rejected);
        let shared = Arc::clone(&self.0);
        if refusal.holds_reservation() {
            tokio::spawn(async move {
                let _token = token;
                shared
                    .finalize(child, JobOutcome::Rejected, Finalizer::Reserved)
                    .await;
            });
            return;
        }
        let refused = tokio::spawn(async move {
            let _token = token;
            shared
                .finalize(child, JobOutcome::Rejected, Finalizer::Caller)
                .await;
        });
        drop(refused.await);
    }

    pub fn disabled(name: &'static str, cleanup_timeout: Duration) -> Self {
        let settings = LaneSettings {
            workers: 1,
            queue_capacity: 1,
            cleanup_timeout: cleanup_timeout.max(Duration::from_secs(1)),
            finalize_concurrency: 1,
            finalize_capacity: 1,
        };
        let lane = Self::build(name, settings);
        lane.shut();
        lane
    }

    pub fn quiesce(&self) {
        self.0.draining.cancel();
    }

    pub fn shut(&self) {
        {
            let mut board = self.0.board();
            board.close();
            self.0.tasks.close();
        }
        self.0.stop.cancel();
        drop(
            self.0
                .running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }

    pub async fn drained(&self, deadline: Instant) -> Result<(), CloseError> {
        timeout_at(deadline, self.0.tasks.wait())
            .await
            .map_err(|_| CloseError { lane: self.0.name })
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        self.shut();
        self.drained(deadline).await
    }

    pub fn executor_snapshot(&self) -> ExecutorSnapshot {
        self.0.executor.snapshot(std::time::Instant::now())
    }

    pub fn queue_snapshot(&self) -> QueueSnapshot {
        let (depth, oldest_queued_age) = self.0.board().queue_values(Instant::now());
        let values = QueueValues {
            depth: u64::try_from(depth).unwrap_or(u64::MAX),
            oldest_queued_age,
        };
        QueueSnapshot::current(values, SampleTime::now())
    }

    pub fn totals(&self) -> WorkerTotals {
        self.0.totals.snapshot()
    }

    pub fn name(&self) -> &'static str {
        self.0.name
    }
}

impl Shared {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn execute(self: Arc<Self>, attempt: Attempt, child: Child) {
        let outcome = self.attempt(attempt, &child.meta, &child.recorder).await;
        self.finalize(child, outcome, Finalizer::Reserved).await;
    }

    async fn attempt(
        &self,
        attempt: Attempt,
        meta: &MessageContext,
        recorder: &CommandStage,
    ) -> JobOutcome {
        let expiry = (!attempt.max_queue_age.is_zero())
            .then(|| attempt.ticket.enqueued_at + attempt.max_queue_age);
        let waiting = self.wait_for_worker(expiry).await;
        self.board().leave_queue(attempt.ticket);
        let permit = match waiting {
            Wait::Worker(permit) => permit,
            Wait::Stale => return self.discard(attempt.run, DiscardReason::Stale),
            Wait::Shutdown => return self.discard(attempt.run, DiscardReason::Shutdown),
        };
        if self.draining.is_cancelled() {
            return self.discard(attempt.run, DiscardReason::Shutdown);
        }
        if expiry.is_some_and(|expiry| Instant::now() >= expiry) {
            return self.discard(attempt.run, DiscardReason::Stale);
        }
        let running = self.executor.begin_attempt(std::time::Instant::now());
        let deadline = (!attempt.timeout.is_zero()).then(|| Instant::now() + attempt.timeout);
        let meta = meta.clone();
        let run = attempt.run;
        let stage = Attribution::Job(recorder.clone());
        let handle = tokio::spawn(stage.scope(async move { run(meta).await }));
        let outcome = self.run(handle, deadline).await;
        drop(running);
        self.totals.record_attempt(attempt_outcome(outcome));
        drop(permit);
        outcome
    }

    async fn wait_for_worker(&self, expiry: Option<Instant>) -> Wait {
        let workers = Arc::clone(&self.workers);
        tokio::select! {
            biased;
            () = self.draining.cancelled() => Wait::Shutdown,
            permit = workers.acquire_owned() => permit.map_or(Wait::Shutdown, Wait::Worker),
            () = sleep_until_some(expiry) => Wait::Stale,
        }
    }

    fn dispose<T>(&self, value: T) {
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(value))) {
            report_job_panic(self.name, panic);
        }
    }

    fn discard(&self, run: JobRun, reason: DiscardReason) -> JobOutcome {
        self.dispose(run);
        self.totals.record_discard(reason);
        match reason {
            DiscardReason::Stale => JobOutcome::Stale,
            DiscardReason::Shutdown => JobOutcome::Shutdown,
        }
    }

    async fn run(&self, mut handle: JoinHandle<()>, deadline: Option<Instant>) -> JobOutcome {
        let stopped = tokio::select! {
            biased;
            joined = &mut handle => return joined_outcome(self.name, joined, None),
            () = self.stop.cancelled() => JobOutcome::Shutdown,
            () = sleep_until_some(deadline) => JobOutcome::Timeout,
        };
        handle.abort();
        joined_outcome(self.name, handle.await, Some(stopped))
    }

    async fn acquire_finalizer(
        &self,
        settling: &Settling,
        deadline: Instant,
    ) -> OwnedSemaphorePermit {
        let request = Arc::clone(&self.finalizers).acquire_owned();
        tokio::pin!(request);
        let permit = if let Ok(permit) = timeout_at(deadline, &mut request).await {
            permit
        } else {
            tracing::warn!(
                kind = settling.kind,
                outcome = settling.outcome.into_str(),
                "managed_worker_finalize_queue_timed_out"
            );
            request.await
        };
        permit.expect("finalizer semaphore is never closed")
    }

    async fn finalize(&self, child: Child, outcome: JobOutcome, finalizer: Finalizer) {
        let Child {
            kind,
            meta,
            paid_work,
            settle,
            settled,
            recorder,
        } = child;
        let settling = Settling { kind, outcome };
        let start = Instant::now();
        let deadline = start.checked_add(self.finalize_budget).unwrap_or(start);
        recorder.join_receipts().await;
        let permit = match finalizer {
            Finalizer::Reserved => Some(self.acquire_finalizer(&settling, deadline).await),
            Finalizer::Caller => None,
        };
        let own_deadline = Instant::now()
            .checked_add(self.cleanup_timeout)
            .map_or(deadline, |own| own.min(deadline));
        let stage = Attribution::Job(recorder.clone());
        let task = tokio::spawn(async move {
            let work = async move { settle(meta, outcome).await };
            stage.scope(Finalization::run(own_deadline, work)).await
        });
        let result = match task.await {
            Ok(Some(actual)) => actual,
            Ok(None) => {
                tracing::warn!(
                    kind,
                    outcome = outcome.into_str(),
                    "managed_worker_finalize_timed_out"
                );
                Outcome::Unknown
            }
            Err(error) => {
                report_failed_settle(&settling, error);
                Outcome::Unknown
            }
        };
        drop(permit);
        self.dispose(paid_work);
        if matches!(finalizer, Finalizer::Reserved) {
            self.board().release_reservation();
        }
        settled.send(result.combine(recorder.reported())).ok();
    }
}

fn report_failed_settle(settling: &Settling, error: tokio::task::JoinError) {
    if let Ok(panic) = error.try_into_panic() {
        let panic = chatbot_platform::background::panic_message(panic);
        tracing::error!(kind = settling.kind, outcome = settling.outcome.into_str(), %panic, "managed_worker_finalize_panicked");
    } else {
        tracing::warn!(
            kind = settling.kind,
            outcome = settling.outcome.into_str(),
            "managed_worker_finalize_canceled"
        );
    }
}

async fn sleep_until_some(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn report_job_panic(lane: &str, panic: Box<dyn std::any::Any + Send>) {
    let panic = chatbot_platform::background::panic_message(panic);
    tracing::error!(lane, %panic, "managed_worker_job_panicked");
}

fn joined_outcome(
    lane: &str,
    joined: Result<(), tokio::task::JoinError>,
    stopped: Option<JobOutcome>,
) -> JobOutcome {
    match joined {
        Ok(()) => JobOutcome::Success,
        Err(error) if error.is_panic() => {
            report_job_panic(lane, error.into_panic());
            stopped.unwrap_or(JobOutcome::Panic)
        }
        Err(_) => stopped.unwrap_or(JobOutcome::Canceled),
    }
}

const fn attempt_outcome(outcome: JobOutcome) -> AttemptOutcome {
    match outcome {
        JobOutcome::Success => AttemptOutcome::Success,
        JobOutcome::Timeout => AttemptOutcome::Timeout,
        JobOutcome::Panic => AttemptOutcome::Panic,
        JobOutcome::Shutdown | JobOutcome::Canceled => AttemptOutcome::Canceled,
        JobOutcome::Rejected | JobOutcome::Stale => AttemptOutcome::OutcomeUnknown,
    }
}
