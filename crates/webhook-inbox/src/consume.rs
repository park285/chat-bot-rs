use std::sync::Arc;
use std::time::SystemTime;

use tokio::task::JoinSet;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at};

use super::diagnostics::BacklogSchedule;
use super::item::{self, Slot};
use super::outcome::Outcome;
use super::processing::Dispatcher;
use super::shared::Shared;
use chatbot_state::storage::webhook_inbox::{Error, Item};

struct Consumer<D> {
    shared: Arc<Shared>,
    dispatcher: Arc<D>,
    schedule: BacklogSchedule,
    next_retry: Option<Instant>,
}

pub async fn run<D: Dispatcher>(shared: Arc<Shared>, dispatcher: Arc<D>) {
    let period = shared.settings.poll_interval;
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut consumer = Consumer {
        shared,
        dispatcher,
        schedule: BacklogSchedule::default(),
        next_retry: None,
    };
    while !consumer.shared.loops.is_cancelled() {
        consumer.poll().await;
        if !consumer.idle(&mut ticks).await {
            break;
        }
    }
}

impl<D: Dispatcher> Consumer<D> {
    async fn poll(&mut self) {
        let now = Instant::now();
        let available = self.shared.capacity.available(&self.shared.settings);
        if available > 0
            && let Some(generation) = self.shared.dispatch_ready.ready_generation()
            && let Err(error) = self
                .claim(
                    available.min(self.shared.settings.claim_batch_size),
                    generation,
                )
                .await
            && !self.shared.quiet(&error)
        {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "webhook_inbox_claim_failed"
            );
        }
        if !self.shared.loops.is_cancelled() {
            self.shared.refresh_backlog(&mut self.schedule, now).await;
        }
    }

    async fn claim(&mut self, limit: usize, generation: u64) -> Result<(), Error> {
        let _claim = self.shared.releases.token();
        if self.shared.loops.is_cancelled() {
            return Ok(());
        }
        let gate = Arc::clone(&self.shared.dispatch_ready);
        let ready = move || gate.ready_generation() == Some(generation);
        let claimed = tokio::select! {
            biased;
            () = self.shared.forced.cancelled() => {
                self.shared.release_failed.set(()).ok();
                return Ok(());
            }
            result = self.shared.repo.poll(limit, ready) => result.inspect_err(|error| {
                if matches!(error, Error::ClaimUnknown { release: Some(_), .. })
                    && self.shared.loops.is_cancelled()
                {
                    self.shared.release_failed.set(()).ok();
                }
            })?,
        };
        self.next_retry = claimed.next_available_at.and_then(|at| {
            let wait = at.duration_since(SystemTime::now()).unwrap_or_default();
            Instant::now().checked_add(wait)
        });
        self.shared
            .record_decode_failures(&claimed.decode_failed_row_ids);
        let follow = claimed.items.len() == limit || !claimed.decode_failed_row_ids.is_empty();
        self.dispatch_claimed(claimed.items, generation).await;
        if follow && self.shared.capacity.available(&self.shared.settings) > 0 {
            self.shared.wake.notify_one();
        }
        Ok(())
    }

    async fn dispatch_claimed(&self, items: Vec<Item>, generation: u64) {
        let mut pending = items.into_iter();
        let mut stopped = None;
        for item in &mut pending {
            if self.shared.loops.is_cancelled() {
                stopped = Some(item);
                break;
            }
            self.spawn(item, generation);
        }
        if let Some(first) = stopped {
            self.shared
                .release_cancelled(std::iter::once(first).chain(pending))
                .await;
        }
    }

    fn spawn(&self, item: Item, generation: u64) {
        let slot = Slot::claim(&self.shared, &item, generation);
        let task = item::run(
            Arc::clone(&self.shared),
            Arc::clone(&self.dispatcher),
            item,
            slot,
        );
        self.shared.tasks.spawn(task);
    }

    async fn idle(&mut self, ticks: &mut Interval) -> bool {
        let retry = self.next_retry.take();
        tokio::select! {
            biased;
            () = self.shared.loops.cancelled() => false,
            () = self.shared.wake.notified() => true,
            () = tokio::time::sleep_until(retry.unwrap_or_else(Instant::now)), if retry.is_some() => true,
            _ = ticks.tick() => true,
        }
    }
}

async fn drain_join_set(set: &mut JoinSet<()>) {
    while set.join_next().await.is_some() {}
}

impl Shared {
    pub(super) async fn release_cancelled(self: &Arc<Self>, items: impl IntoIterator<Item = Item>) {
        if self.forced.is_cancelled() {
            self.release_failed.set(()).ok();
            return;
        }
        let mut set = self.spawn_cancelled_releases(items);
        if !self.await_cancelled_releases(&mut set).await {
            self.release_failed.set(()).ok();
            set.abort_all();
            drain_join_set(&mut set).await;
        }
    }

    fn spawn_cancelled_releases(
        self: &Arc<Self>,
        items: impl IntoIterator<Item = Item>,
    ) -> JoinSet<()> {
        let mut set = JoinSet::new();
        for item in items {
            let shared = Arc::clone(self);
            set.spawn(async move {
                shared.finalize(&item, Outcome::Shutdown, false).await;
            });
        }
        set
    }

    async fn await_cancelled_releases(&self, set: &mut JoinSet<()>) -> bool {
        tokio::select! {
            biased;
            () = self.forced.cancelled() => false,
            timed = tokio::time::timeout(
                self.settings.cleanup_timeout,
                drain_join_set(set),
            ) => timed.is_ok(),
        }
    }

    pub(super) async fn refresh_backlog(&self, schedule: &mut BacklogSchedule, now: Instant) {
        if schedule.active_due(now) {
            self.refresh_active().await;
        }
        if schedule.terminal_due(now) && self.refresh_terminal().await {
            schedule.terminal_refreshed(now);
        }
    }

    async fn refresh_active(&self) {
        match self.repo.active_backlog().await {
            Ok(active) => self.ledger().backlog.oldest_retry_age = active.oldest_retry_age,
            Err(error) if self.quiet(&error) => {}
            Err(error) => tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "webhook_inbox_active_snapshot_failed"
            ),
        }
    }

    async fn refresh_terminal(&self) -> bool {
        match self.repo.terminal_backlog().await {
            Ok(terminal) => {
                let mut ledger = self.ledger();
                ledger.backlog.dead = terminal.dead;
                ledger.backlog.unresolved_dead = terminal.unresolved_dead;
                ledger.backlog.oldest_dead_age = terminal.oldest_dead_age;
                true
            }
            Err(error) => {
                if !self.quiet(&error) {
                    tracing::warn!(
                        error = &error as &(dyn std::error::Error + 'static),
                        "webhook_inbox_terminal_snapshot_failed"
                    );
                }
                false
            }
        }
    }
}
