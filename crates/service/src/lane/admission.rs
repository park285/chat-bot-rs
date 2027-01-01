use std::collections::BTreeMap;
use std::time::Duration;

use thiserror::Error;
use tokio::time::Instant;
use workercontract::{MAX_CONFIGURED_WORKERS, MAX_QUEUE_CAPACITY_ITEMS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneSettings {
    pub workers: usize,
    pub queue_capacity: usize,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SettingsError {
    #[error("managed worker pool: workers must be in 1..4096")]
    Workers,
    #[error("managed worker pool: queue size must be in 1..1048576")]
    QueueCapacity,
    #[error("managed worker pool: finalize timeout must be positive")]
    CleanupTimeout,
    #[error("managed worker pool: finalize concurrency must be in 1..4096")]
    FinalizeConcurrency,
    #[error("managed worker pool: finalize queue size must be in finalize concurrency..1048576")]
    FinalizeCapacity,
}

impl LaneSettings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if !(1..=MAX_CONFIGURED_WORKERS).contains(&self.workers) {
            return Err(SettingsError::Workers);
        }
        if !(1..=MAX_QUEUE_CAPACITY_ITEMS).contains(&self.queue_capacity) {
            return Err(SettingsError::QueueCapacity);
        }
        if self.cleanup_timeout.is_zero() {
            return Err(SettingsError::CleanupTimeout);
        }
        if !(1..=MAX_CONFIGURED_WORKERS).contains(&self.finalize_concurrency) {
            return Err(SettingsError::FinalizeConcurrency);
        }
        if !(self.finalize_concurrency..=MAX_QUEUE_CAPACITY_ITEMS).contains(&self.finalize_capacity)
        {
            return Err(SettingsError::FinalizeCapacity);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum Refusal {
    Closed,
    FinalizerCapacity,
    QueueFull,
}

impl Refusal {
    pub const fn holds_reservation(self) -> bool {
        matches!(self, Self::QueueFull)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    id: u64,
    pub enqueued_at: Instant,
}

pub struct Board {
    queue_capacity: usize,
    finalize_capacity: usize,
    closed: bool,
    next: u64,
    queued: BTreeMap<u64, Instant>,
    reserved: usize,
}

impl Board {
    pub const fn new(settings: LaneSettings) -> Self {
        Self {
            queue_capacity: settings.queue_capacity,
            finalize_capacity: settings.finalize_capacity,
            closed: false,
            next: 0,
            queued: BTreeMap::new(),
            reserved: 0,
        }
    }

    pub fn admit(&mut self, now: Instant) -> Result<Ticket, Refusal> {
        if self.closed {
            return Err(Refusal::Closed);
        }
        if self.reserved >= self.finalize_capacity {
            return Err(Refusal::FinalizerCapacity);
        }
        self.reserved += 1;
        if self.queued.len() >= self.queue_capacity {
            return Err(Refusal::QueueFull);
        }
        self.next += 1;
        self.queued.insert(self.next, now);
        Ok(Ticket {
            id: self.next,
            enqueued_at: now,
        })
    }

    pub fn leave_queue(&mut self, ticket: Ticket) {
        self.queued.remove(&ticket.id);
    }

    pub const fn release_reservation(&mut self) {
        self.reserved = self.reserved.saturating_sub(1);
    }

    pub const fn close(&mut self) {
        self.closed = true;
    }

    pub fn queue_values(&self, now: Instant) -> (usize, Duration) {
        let oldest = self
            .queued
            .first_key_value()
            .map_or(Duration::ZERO, |(_, enqueued)| {
                now.saturating_duration_since(*enqueued)
            });
        (self.queued.len(), oldest)
    }
}
