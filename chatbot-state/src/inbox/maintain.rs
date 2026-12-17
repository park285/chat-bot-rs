use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::shared::Shared;
use crate::storage::webhook_inbox::{Error, ExpiredClaims};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cleaner {
    LeaseRecovery,
    StaleSweep,
    TerminalPrune,
}

impl Cleaner {
    const fn name(self) -> &'static str {
        match self {
            Self::LeaseRecovery => "lease_recovery",
            Self::StaleSweep => "stale_sweep",
            Self::TerminalPrune => "terminal_prune",
        }
    }
}

struct Batch {
    changed: usize,
    full: bool,
}

#[derive(Debug)]
enum Sweep {
    Done(usize),
    Capped(usize),
    Failed(usize, Error),
    Stopped,
}

pub(super) async fn run(shared: Arc<Shared>) {
    let period = shared.maintenance_interval();
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_prune = None;
    while !shared.loops.is_cancelled() {
        shared.maintain(&mut last_prune).await;
        tokio::select! {
            biased;
            () = shared.loops.cancelled() => break,
            _ = ticks.tick() => {}
        }
    }
}

impl Shared {
    pub(super) async fn maintain(&self, last_prune: &mut Option<Instant>) {
        let now = SystemTime::now();
        let started = Instant::now();
        let budget = self.maintenance_interval() / 3;
        self.clean(Cleaner::LeaseRecovery, now, budget).await;
        self.clean(Cleaner::StaleSweep, now, budget).await;
        if self.prune_due(last_prune, started) {
            self.clean(Cleaner::TerminalPrune, now, budget).await;
        }
    }

    fn prune_due(&self, last_prune: &mut Option<Instant>, now: Instant) -> bool {
        if last_prune
            .is_some_and(|last| now.saturating_duration_since(last) < self.settings.prune_interval)
        {
            return false;
        }
        *last_prune = Some(now);
        true
    }

    pub(super) async fn clean(&self, cleaner: Cleaner, now: SystemTime, budget: Duration) {
        let deadline = Instant::now() + budget;
        let sweep = self.sweep(cleaner, now, deadline).await;
        self.report(cleaner, sweep);
        if !self.loops.is_cancelled() && Instant::now() >= deadline {
            tracing::warn!(
                cleaner = cleaner.name(),
                "webhook_inbox_maintenance_cleaner_deadline_exceeded"
            );
        }
    }

    async fn sweep(&self, cleaner: Cleaner, now: SystemTime, deadline: Instant) -> Sweep {
        let mut total = 0_usize;
        for _ in 0..self.settings.prune_max_batches {
            if self.loops.is_cancelled() {
                return Sweep::Stopped;
            }
            let page = match self.batch(cleaner, now, deadline).await {
                Ok(page) => page,
                Err(error) => return Sweep::Failed(total, error),
            };
            total = total.saturating_add(page.changed);
            if !page.full {
                return Sweep::Done(total);
            }
        }
        Sweep::Capped(total)
    }

    async fn batch(
        &self,
        cleaner: Cleaner,
        now: SystemTime,
        deadline: Instant,
    ) -> Result<Batch, Error> {
        let limit = self.settings.prune_batch_size;
        let deadline = Some(deadline);
        let recovery = match cleaner {
            Cleaner::LeaseRecovery => {
                let expired = ExpiredClaims {
                    now,
                    max_attempts: i64::from(self.settings.max_attempts),
                    limit,
                };
                self.repo.recover_expired_claims(expired, deadline).await?
            }
            Cleaner::StaleSweep => {
                let before = earlier(now, self.settings.max_queue_age);
                self.repo.mark_stale_before(before, limit, deadline).await?
            }
            Cleaner::TerminalPrune => {
                let before = earlier(now, self.policy.terminal_retention);
                let changed = self
                    .repo
                    .prune_terminal_before(before, limit, deadline)
                    .await?;
                return Ok(Batch {
                    changed,
                    full: changed == limit,
                });
            }
        };
        self.record_recovery(recovery, cleaner.name());
        if recovery.count() > 0 {
            self.wake.notify_one();
        }
        Ok(Batch {
            changed: recovery.count(),
            full: recovery.count() + recovery.blocked == limit,
        })
    }

    fn report(&self, cleaner: Cleaner, sweep: Sweep) {
        match sweep {
            Sweep::Stopped => {}
            Sweep::Failed(_, error) if self.quiet(&error) => {}
            Sweep::Failed(rows, error) => failed(cleaner, rows, &error),
            Sweep::Capped(rows) => capped(cleaner, rows),
            Sweep::Done(rows) => done(cleaner, rows),
        }
    }
}

fn failed(cleaner: Cleaner, rows: usize, error: &Error) {
    match cleaner {
        Cleaner::LeaseRecovery => {
            tracing::warn!(
                recovered = rows,
                error = error as &(dyn std::error::Error + 'static),
                "webhook_inbox_lease_recovery_failed"
            );
        }
        Cleaner::StaleSweep => {
            tracing::warn!(
                swept = rows,
                error = error as &(dyn std::error::Error + 'static),
                "webhook_inbox_stale_sweep_failed"
            );
        }
        Cleaner::TerminalPrune => {
            tracing::warn!(
                deleted = rows,
                error = error as &(dyn std::error::Error + 'static),
                "webhook_inbox_terminal_prune_failed"
            );
        }
    }
}

fn capped(cleaner: Cleaner, rows: usize) {
    match cleaner {
        Cleaner::LeaseRecovery => {
            tracing::warn!(recovered = rows, "webhook_inbox_lease_recovery_pass_capped");
        }
        Cleaner::StaleSweep => {
            tracing::warn!(swept = rows, "webhook_inbox_stale_sweep_pass_capped");
        }
        Cleaner::TerminalPrune => done(cleaner, rows),
    }
}

fn done(cleaner: Cleaner, rows: usize) {
    if cleaner == Cleaner::TerminalPrune && rows > 0 {
        tracing::info!(rows, "webhook_inbox_terminal_rows_pruned");
    }
}

fn earlier(now: SystemTime, by: Duration) -> SystemTime {
    now.checked_sub(by).unwrap_or(UNIX_EPOCH)
}
