use std::mem;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use chatbot_observability::analytics::{self, Observation, Provider, Usage};
use tokio::sync::SemaphorePermit;
use tokio::task::{JoinError, JoinHandle};

use super::outcome::Outcome;
use super::processing::{Dispatcher, Finish, Job, Processing, ProcessingTiming};
use super::shared::{Shared, WORKER_KIND};
use chatbot_platform::background::panic_message;
use chatbot_state::storage::webhook_inbox::Item;

pub struct Slot {
    shared: Arc<Shared>,
    id: i64,
    generation: u64,
    release: Option<tokio_util::task::task_tracker::TaskTrackerToken>,
    queued: bool,
    reserved: bool,
}

impl Slot {
    pub(super) fn claim(shared: &Arc<Shared>, item: &Item, generation: u64) -> Self {
        shared.capacity.queued.fetch_add(1, Ordering::AcqRel);
        shared.capacity.reserved.fetch_add(1, Ordering::AcqRel);
        shared.ledger().buffered.insert(item.id, item.eligible_at);
        Self {
            shared: Arc::clone(shared),
            id: item.id,
            generation,
            release: Some(shared.releases.token()),
            queued: true,
            reserved: true,
        }
    }

    pub(super) fn dequeue(&mut self) {
        if mem::take(&mut self.queued) {
            if self.shared.capacity.queued.fetch_sub(1, Ordering::AcqRel)
                == self.shared.settings.queue_size
            {
                self.shared.wake.notify_one();
            }
            self.shared.ledger().buffered.remove(&self.id);
        }
    }

    pub(super) fn release(&mut self) {
        if mem::take(&mut self.reserved)
            && self.shared.capacity.reserved.fetch_sub(1, Ordering::AcqRel)
                == self.shared.settings.finalize_capacity
        {
            self.shared.wake.notify_one();
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.dequeue();
        self.release();
    }
}

pub async fn run<D: Dispatcher>(
    shared: Arc<Shared>,
    dispatcher: Arc<D>,
    item: Item,
    mut slot: Slot,
) {
    let now = SystemTime::now();
    let Some(remaining) = remaining_queue_age(shared.settings.max_queue_age, item.created_at, now)
    else {
        slot.dequeue();
        shared.discard_stale(&item).await;
        return;
    };
    let observation = Observation::start(Provider::Chatbot, "webhook", "", "request");
    let permit = match shared
        .wait_for_worker(remaining, item.created_at, slot.generation)
        .await
    {
        Ok(permit) => permit,
        Err(outcome) => {
            slot.dequeue();
            shared.finalize(&item, outcome, false).await;
            return;
        }
    };
    slot.dequeue();
    drop(slot.release.take());
    let processing = Processing::for_claim(
        shared.repo.effect_claim(&item),
        shared.settings.cleanup_timeout,
    );
    let job = job(&item, processing.clone());
    let outcome = shared.attempt(dispatcher, job, permit).await;
    match processing.finish_parent(outcome) {
        Finish::Done(outcome) => settle(&shared, &item, outcome, observation).await,
        Finish::Join(children) => {
            drop(slot);
            let settling = Arc::clone(&shared);
            shared.settlements.spawn(async move {
                let outcome = processing.join(children).await;
                settle(&settling, &item, outcome, observation).await;
            });
        }
    }
}

async fn settle(shared: &Shared, item: &Item, outcome: Outcome, observation: Observation) {
    let settled = shared.finalize(item, outcome, true).await;
    shared
        .analytics
        .record(observation.finish(Usage::default(), observed(settled)));
}

const fn observed(outcome: Outcome) -> analytics::Outcome {
    match outcome {
        Outcome::Success => analytics::Outcome::Succeeded,
        Outcome::Shutdown | Outcome::Canceled => analytics::Outcome::Canceled,
        Outcome::Unknown => analytics::Outcome::Unknown,
        Outcome::Rejected
        | Outcome::Stale
        | Outcome::Panic
        | Outcome::Timeout
        | Outcome::Failed
        | Outcome::Permanent => analytics::Outcome::Failed,
    }
}

pub fn remaining_queue_age(
    max_age: Duration,
    created_at: SystemTime,
    now: SystemTime,
) -> Option<Duration> {
    match now.duration_since(created_at) {
        Ok(elapsed) => max_age
            .checked_sub(elapsed)
            .filter(|remaining| !remaining.is_zero()),
        Err(ahead) => Some(max_age.saturating_add(ahead.duration())),
    }
}

fn job(item: &Item, processing: Processing) -> Job {
    Job {
        message: item.message.clone(),
        message_id: item.message_id.trim().to_owned(),
        timing: ProcessingTiming {
            admitted_at: item.created_at,
            started_at: SystemTime::now(),
        },
        processing,
    }
}

impl Shared {
    async fn wait_for_worker(
        &self,
        remaining: Duration,
        created_at: SystemTime,
        generation: u64,
    ) -> Result<SemaphorePermit<'_>, Outcome> {
        let permit = tokio::select! {
            biased;
            () = self.loops.cancelled() => return Err(Outcome::Shutdown),
            () = self.jobs.cancelled() => return Err(Outcome::Shutdown),
            () = tokio::time::sleep(remaining) => return Err(Outcome::Stale),
            () = self.dispatch_ready.closed(generation) => return Err(Outcome::Rejected),
            acquired = self.workers.acquire() => acquired.map_err(|_| Outcome::Shutdown)?,
        };
        if self.loops.is_cancelled() || self.jobs.is_cancelled() {
            return Err(Outcome::Shutdown);
        }
        remaining_queue_age(self.settings.max_queue_age, created_at, SystemTime::now())
            .ok_or(Outcome::Stale)?;
        if self.dispatch_ready.ready_generation() != Some(generation) {
            return Err(Outcome::Rejected);
        }
        Ok(permit)
    }

    async fn attempt<D: Dispatcher>(
        &self,
        dispatcher: Arc<D>,
        job: Job,
        permit: SemaphorePermit<'_>,
    ) -> Outcome {
        let running = self.executor.begin_attempt(std::time::Instant::now());
        let mut handler = tokio::spawn(async move { dispatcher.dispatch(job).await });
        let stopped = tokio::select! {
            biased;
            joined = &mut handler => Err(joined),
            () = tokio::time::sleep(self.settings.job_timeout) => Ok(Outcome::Timeout),
            () = self.jobs.cancelled() => Ok(Outcome::Shutdown),
        };
        let outcome = match stopped {
            Err(joined) => handler_outcome(joined, Outcome::Shutdown),
            Ok(stopped) => self.wind_down(handler, stopped).await,
        };
        drop(permit);
        drop(running);
        outcome
    }

    async fn wind_down(&self, mut handler: JoinHandle<()>, stopped: Outcome) -> Outcome {
        tokio::select! {
            biased;
            joined = &mut handler => return handler_outcome(joined, Outcome::Shutdown),
            () = tokio::time::sleep(self.settings.cleanup_timeout) => {}
            () = self.forced.cancelled() => {}
        }
        handler.abort();
        handler_outcome(handler.await, stopped)
    }
}

fn handler_outcome(joined: Result<(), JoinError>, canceled: Outcome) -> Outcome {
    match joined {
        Ok(()) => Outcome::Success,
        Err(error) if error.is_panic() => {
            let panic = panic_message(error.into_panic());
            tracing::error!(kind = WORKER_KIND, %panic, "managed_worker_job_panicked");
            Outcome::Panic
        }
        Err(_) => canceled,
    }
}
