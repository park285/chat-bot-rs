use std::sync::Arc;

use chatbot_platform::digest::log_ref;
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinError;
use tokio::time::{Instant, sleep_until, timeout_at};
use workercontract::{AdmissionResult, AttemptOutcome, DiscardReason};

use super::super::memoryv2::ContextError;
use super::claims::{Admission, Front, after};
use super::error::{CloseError, CompactError};
use super::holds::Claim;
use super::{COMPACTION_JOB_KIND, Shared};

impl Shared {
    pub(super) fn schedule(&self, sid: &str) {
        if self.patcher.is_none() {
            return;
        }
        let capacity = self.compaction.queue_size;
        let admission = self.claims().admit(sid, capacity, Instant::now());
        match admission {
            Admission::Queued => {
                self.totals.record_admission(AdmissionResult::Accepted);
                self.wake.notify_one();
            }
            Admission::Full => {
                self.totals.record_admission(AdmissionResult::Rejected);
                tracing::warn!(
                    sid_ref = %log_ref(sid),
                    "session_memoryv2_compaction_queue_full"
                );
            }
            Admission::Coalesced | Admission::Closed => {}
        }
    }

    fn expire(&self, now: Instant) -> Front {
        let front = self.claims().expire(now, self.compaction.max_queue_age);
        for _ in 0..front.stale {
            self.totals.record_discard(DiscardReason::Stale);
        }
        front
    }

    fn next(&self) -> Option<String> {
        if self.expire(Instant::now()).depth == 0 {
            return None;
        }
        self.claims().pop()
    }
}

pub(super) async fn dispatch(shared: Arc<Shared>) {
    while step(&shared).await {}
}

async fn step(shared: &Arc<Shared>) -> bool {
    let front = shared.expire(Instant::now());
    if front.depth == 0 {
        return idle(shared).await;
    }
    let expiry = front.expiry.unwrap_or_else(Instant::now);
    tokio::select! {
        biased;
        () = shared.stop.cancelled() => false,
        () = sleep_until(expiry), if front.expiry.is_some() => true,
        permit = Arc::clone(&shared.workers).acquire_owned() => {
            permit.is_ok_and(|permit| launch(shared, permit))
        }
    }
}

async fn idle(shared: &Shared) -> bool {
    tokio::select! {
        biased;
        () = shared.stop.cancelled() => false,
        () = shared.wake.notified() => true,
    }
}

fn launch(shared: &Arc<Shared>, permit: OwnedSemaphorePermit) -> bool {
    if let Some(sid) = shared.next() {
        let claim = Claim::held(Arc::clone(shared), sid);
        shared
            .tasks
            .spawn(attempt(Arc::clone(shared), claim, permit));
    }
    true
}

async fn attempt(shared: Arc<Shared>, claim: Claim, permit: OwnedSemaphorePermit) {
    let started = shared.executor.begin_attempt(std::time::Instant::now());
    let deadline = after(Instant::now(), shared.compaction.job_timeout);
    let run = shared
        .tasks
        .spawn(run_claim(Arc::clone(&shared), claim, deadline));
    let outcome = run.await.unwrap_or_else(|error| joined(&error));
    shared.totals.record_attempt(outcome);
    drop(started);
    drop(permit);
}

fn joined(error: &JoinError) -> AttemptOutcome {
    if error.is_panic() {
        tracing::error!(kind = COMPACTION_JOB_KIND, "managed_worker_job_panicked");
        return AttemptOutcome::Panic;
    }
    AttemptOutcome::Canceled
}

async fn run_claim(shared: Arc<Shared>, mut claim: Claim, deadline: Instant) -> AttemptOutcome {
    let mut outcome = AttemptOutcome::Success;
    loop {
        if claim.take_pending() {
            outcome = match shared.run_once(claim.sid(), deadline).await {
                Ok(()) => AttemptOutcome::Success,
                Err(CompactError::Timeout) => return AttemptOutcome::Timeout,
                Err(CompactError::Canceled) => return AttemptOutcome::Canceled,
                Err(CompactError::Panicked) => return AttemptOutcome::Panic,
                Err(CompactError::Storage(ContextError::CommitUnknown { .. })) => {
                    AttemptOutcome::OutcomeUnknown
                }
                Err(_) => AttemptOutcome::Failed,
            };
        }
        if !claim.settle() {
            return outcome;
        }
    }
}

impl Shared {
    async fn run_once(self: &Arc<Self>, sid: &str, deadline: Instant) -> Result<(), CompactError> {
        match self.maybe_compact(sid, deadline).await {
            Ok(compacted) => {
                if compacted {
                    tracing::debug!(sid_ref = %log_ref(sid), "session_memoryv2_compacted");
                }
                Ok(())
            }
            Err(error) => {
                tracing::warn!(
                    sid_ref = %log_ref(sid),
                    error = &error as &(dyn std::error::Error + 'static),
                    "session_memoryv2_compact_failed"
                );
                Err(error)
            }
        }
    }
}

pub(super) async fn close(shared: &Shared, deadline: Instant) -> Result<(), CloseError> {
    let drained = shared.claims().close();
    for _ in 0..drained {
        shared.totals.record_discard(DiscardReason::Shutdown);
    }
    shared.stop.cancel();
    shared.tasks.close();
    drop(shared.running().take());
    timeout_at(deadline, shared.tasks.wait())
        .await
        .map_err(|_| CloseError {
            pending: shared.tasks.len(),
        })
}

pub(super) fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}
