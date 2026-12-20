use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use chatbot_platform::inbox_status::TransitionLabel;
use chatbot_state::storage::webhook_inbox::DeadReason;

#[derive(Debug, Default)]
pub struct Ledger {
    pub(super) transitions: [u64; 7],
    pub(super) dead_reasons: [u64; 4],
    pub(super) backlog: Backlog,
    pub(super) buffered: HashMap<i64, SystemTime>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Backlog {
    pub(super) dead: usize,
    pub(super) unresolved_dead: usize,
    pub(super) oldest_retry_age: Duration,
    pub(super) oldest_dead_age: Duration,
}

impl Ledger {
    pub(super) const fn record(&mut self, (label, reason): (TransitionLabel, Option<DeadReason>)) {
        self.add(label, 1);
        if let (TransitionLabel::Dead, Some(reason)) = (label, reason) {
            self.add_dead(reason, 1);
        }
    }

    pub(super) const fn add(&mut self, label: TransitionLabel, rows: u64) {
        let total = &mut self.transitions[label as usize];
        *total = total.saturating_add(rows);
    }

    pub(super) const fn add_dead(&mut self, reason: DeadReason, rows: u64) {
        let total = &mut self.dead_reasons[reason.index()];
        *total = total.saturating_add(rows);
    }
}
