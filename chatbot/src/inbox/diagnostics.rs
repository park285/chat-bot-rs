use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use tokio::time::Instant;
use workercontract::{AttemptOutcome, DiscardReason};

use super::outcome::Outcome;
use super::shared::{Shared, count};
use crate::storage::webhook_inbox::{DeadReason, Error, RecoveryResult, Transition};

const ACTIVE_REFRESH: Duration = Duration::from_secs(5);
const TERMINAL_REFRESH: Duration = Duration::from_mins(1);
const TERMINAL_RETRY: Duration = ACTIVE_REFRESH;

pub use crate::platform::inbox_status::{Diagnostics, TransitionLabel};

impl TransitionLabel {
    pub(super) const fn of(error: &Error) -> Self {
        if error.is_claim_lost() {
            Self::ClaimLost
        } else {
            Self::Failed
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Ledger {
    transitions: [u64; 7],
    dead_reasons: [u64; 4],
    pub(super) backlog: Backlog,
    pub(super) buffered: HashMap<i64, SystemTime>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Backlog {
    pub(super) dead: usize,
    pub(super) unresolved_dead: usize,
    pub(super) oldest_retry_age: Duration,
    pub(super) oldest_dead_age: Duration,
}

impl Ledger {
    const fn record(&mut self, (label, reason): (TransitionLabel, Option<DeadReason>)) {
        self.add(label, 1);
        if let (TransitionLabel::Dead, Some(reason)) = (label, reason) {
            self.add_dead(reason, 1);
        }
    }

    const fn add(&mut self, label: TransitionLabel, rows: u64) {
        let total = &mut self.transitions[label as usize];
        *total = total.saturating_add(rows);
    }

    const fn add_dead(&mut self, reason: DeadReason, rows: u64) {
        let total = &mut self.dead_reasons[reason.index()];
        *total = total.saturating_add(rows);
    }
}

const fn classify(result: &Result<Transition, Error>) -> (TransitionLabel, Option<DeadReason>) {
    match result {
        Ok(Transition::Succeeded) => (TransitionLabel::Succeeded, None),
        Ok(Transition::Retry) => (TransitionLabel::Retry, None),
        Ok(Transition::Dead(reason)) => (TransitionLabel::Dead, Some(*reason)),
        Ok(Transition::Stale) => (TransitionLabel::Stale, None),
        Ok(Transition::Released) => (TransitionLabel::Released, None),
        Err(error) => (TransitionLabel::of(error), None),
    }
}

#[derive(Debug, Default)]
pub(super) struct BacklogSchedule {
    active: Option<Instant>,
    terminal: Option<Instant>,
    terminal_attempt: Option<Instant>,
}

impl BacklogSchedule {
    pub(super) fn active_due(&mut self, now: Instant) -> bool {
        if within(self.active, now, ACTIVE_REFRESH) {
            return false;
        }
        self.active = Some(now);
        true
    }

    pub(super) fn terminal_due(&mut self, now: Instant) -> bool {
        if within(self.terminal, now, TERMINAL_REFRESH)
            || within(self.terminal_attempt, now, TERMINAL_RETRY)
        {
            return false;
        }
        self.terminal_attempt = Some(now);
        true
    }

    pub(super) const fn terminal_refreshed(&mut self, now: Instant) {
        self.terminal = Some(now);
        self.terminal_attempt = None;
    }
}

fn within(last: Option<Instant>, now: Instant, interval: Duration) -> bool {
    last.is_some_and(|last| now.saturating_duration_since(last) < interval)
}

impl Shared {
    pub(super) fn diagnostics(&self) -> Diagnostics {
        let ledger = self.ledger();
        let now = SystemTime::now();
        let oldest = ledger
            .buffered
            .values()
            .min()
            .map_or(Duration::ZERO, |eligible| {
                now.duration_since(*eligible).unwrap_or_default()
            });
        Diagnostics {
            transitions: TransitionLabel::ALL
                .map(|label| (label, ledger.transitions[label as usize])),
            dead_reasons: DeadReason::ALL
                .map(|reason| (reason, ledger.dead_reasons[reason.index()])),
            dead_rows: ledger.backlog.dead,
            unresolved_dead_rows: ledger.backlog.unresolved_dead,
            oldest_retry_age: ledger.backlog.oldest_retry_age,
            oldest_dead_age: ledger.backlog.oldest_dead_age,
            local_buffered_depth: ledger.buffered.len(),
            oldest_local_buffered_age: oldest,
        }
    }

    pub(super) fn record_finalize(&self, outcome: Outcome, result: &Result<Transition, Error>) {
        self.ledger().record(classify(result));
        match result {
            Ok(transition) => self.record_settled(outcome, *transition),
            Err(_) if outcome.attempt().is_some() => {
                self.totals.record_attempt(AttemptOutcome::OutcomeUnknown);
            }
            Err(_) => {}
        }
    }

    fn record_settled(&self, outcome: Outcome, transition: Transition) {
        if let Some(attempt) = outcome.attempt() {
            self.totals.record_attempt(attempt);
            return;
        }
        match (outcome, transition) {
            (Outcome::Stale, Transition::Stale) => self.totals.record_discard(DiscardReason::Stale),
            (Outcome::Shutdown, _) => self.totals.record_discard(DiscardReason::Shutdown),
            _ => {}
        }
    }

    pub(super) fn record_transition(&self, result: &Result<Transition, Error>) {
        self.ledger().record(classify(result));
        if matches!(result, Ok(Transition::Stale)) {
            self.totals.record_discard(DiscardReason::Stale);
        }
    }

    pub(super) fn record_decode_failures(&self, row_ids: &[i64]) {
        for row_id in row_ids {
            tracing::warn!(
                inbox_id = *row_id,
                reason = DeadReason::DecodeFailure.as_str(),
                "webhook_inbox_dead_letter"
            );
        }
        let rows = count(row_ids.len());
        let mut ledger = self.ledger();
        ledger.add(TransitionLabel::Dead, rows);
        ledger.add_dead(DeadReason::DecodeFailure, rows);
    }

    pub(super) fn record_recovery(&self, recovery: RecoveryResult, source: &'static str) {
        let exhausted = recovery
            .dead
            .saturating_sub(recovery.unknown)
            .saturating_sub(recovery.permanent);
        for (reason, rows) in [
            (DeadReason::MaxAttempts, exhausted),
            (DeadReason::OutcomeUnknown, recovery.unknown),
            (DeadReason::Permanent, recovery.permanent),
        ] {
            if rows > 0 {
                tracing::warn!(
                    reason = reason.as_str(),
                    source,
                    rows,
                    "webhook_inbox_dead_letter"
                );
            }
        }
        self.ledger().add_recovery(recovery, exhausted);
        for _ in 0..recovery.stale {
            self.totals.record_discard(DiscardReason::Stale);
        }
    }
}

impl Ledger {
    fn add_recovery(&mut self, recovery: RecoveryResult, exhausted: usize) {
        self.add(TransitionLabel::Retry, count(recovery.retried));
        self.add(TransitionLabel::Dead, count(recovery.dead));
        self.add_dead(DeadReason::MaxAttempts, count(exhausted));
        self.add_dead(DeadReason::OutcomeUnknown, count(recovery.unknown));
        self.add_dead(DeadReason::Permanent, count(recovery.permanent));
        self.add(TransitionLabel::Succeeded, count(recovery.completed));
        self.add(TransitionLabel::Stale, count(recovery.stale));
    }
}
