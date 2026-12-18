use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::Shared;
use super::error::StoreError;

const FAR_FUTURE: Duration = Duration::from_hours(24 * 365 * 30);

#[derive(Debug)]
struct Queued {
    sid: String,
    enqueued: Instant,
}

#[derive(Debug, Default)]
pub(super) struct Claims {
    in_flight: HashSet<String>,
    pending: HashSet<String>,
    committing: HashSet<String>,
    orphaned: HashSet<String>,
    queue: VecDeque<Queued>,
    closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Admission {
    Queued,
    Coalesced,
    Full,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Front {
    pub(super) stale: usize,
    pub(super) depth: usize,
    pub(super) expiry: Option<Instant>,
}

pub(super) fn after(start: Instant, budget: Duration) -> Instant {
    start
        .checked_add(budget)
        .unwrap_or_else(|| start + FAR_FUTURE)
}

impl Claims {
    pub(super) fn admit(&mut self, sid: &str, capacity: usize, now: Instant) -> Admission {
        if self.closed {
            return Admission::Closed;
        }
        self.pending.insert(sid.to_owned());
        if self.in_flight.contains(sid) {
            return Admission::Coalesced;
        }
        if self.queue.len() >= capacity {
            self.pending.remove(sid);
            return Admission::Full;
        }
        self.in_flight.insert(sid.to_owned());
        self.queue.push_back(Queued {
            sid: sid.to_owned(),
            enqueued: now,
        });
        Admission::Queued
    }

    pub(super) fn start(&mut self, sid: &str) -> Result<bool, StoreError> {
        if self.closed {
            return Err(StoreError::Closed);
        }
        Ok(self.in_flight.insert(sid.to_owned()))
    }

    pub(super) fn take_pending(&mut self, sid: &str) -> bool {
        self.pending.remove(sid)
    }

    pub(super) fn settle(&mut self, sid: &str) -> bool {
        if self.pending.contains(sid) {
            return true;
        }
        self.in_flight.remove(sid);
        false
    }

    pub(super) fn release(&mut self, sid: &str) {
        self.pending.remove(sid);
        self.in_flight.remove(sid);
    }

    fn abandon(&mut self, sid: &str) {
        if self.committing.contains(sid) {
            self.orphaned.insert(sid.to_owned());
        } else {
            self.release(sid);
        }
    }

    fn end_commit(&mut self, sid: &str) {
        self.committing.remove(sid);
        if self.orphaned.remove(sid) {
            self.release(sid);
        }
    }

    pub(super) fn expire(&mut self, now: Instant, max_age: Duration) -> Front {
        let mut stale = 0;
        while let Some(front) = self.queue.front() {
            let expiry = after(front.enqueued, max_age);
            if now < expiry {
                return Front {
                    stale,
                    depth: self.queue.len(),
                    expiry: Some(expiry),
                };
            }
            if let Some(expired) = self.queue.pop_front() {
                self.release(&expired.sid);
                stale += 1;
            }
        }
        Front {
            stale,
            ..Front::default()
        }
    }

    pub(super) fn pop(&mut self) -> Option<String> {
        self.queue.pop_front().map(|queued| queued.sid)
    }

    pub(super) fn close(&mut self) -> usize {
        self.closed = true;
        let drained: Vec<Queued> = self.queue.drain(..).collect();
        for queued in &drained {
            self.release(&queued.sid);
        }
        drained.len()
    }

    pub(super) fn queue_values(&self, now: Instant) -> (usize, Duration) {
        let oldest = self.queue.front().map_or(Duration::ZERO, |front| {
            now.saturating_duration_since(front.enqueued)
        });
        (self.queue.len(), oldest)
    }

    #[cfg(test)]
    pub(super) fn claimed(&self, sid: &str) -> (bool, bool) {
        (self.in_flight.contains(sid), self.pending.contains(sid))
    }

    #[cfg(test)]
    pub(super) fn committing(&self, sid: &str) -> bool {
        self.committing.contains(sid)
    }
}

pub(super) struct Claim {
    shared: Arc<Shared>,
    sid: String,
    held: bool,
}

impl Claim {
    pub(super) const fn held(shared: Arc<Shared>, sid: String) -> Self {
        Self {
            shared,
            sid,
            held: true,
        }
    }

    pub(super) fn sid(&self) -> &str {
        &self.sid
    }

    pub(super) fn take_pending(&self) -> bool {
        self.shared.claims().take_pending(&self.sid)
    }

    pub(super) fn settle(&mut self) -> bool {
        let keep = self.shared.claims().settle(&self.sid);
        self.held = keep;
        keep
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.held {
            self.shared.claims().abandon(&self.sid);
        }
    }
}

pub(super) struct CommitHold {
    shared: Arc<Shared>,
    sid: String,
}

impl CommitHold {
    pub(super) fn begin(shared: Arc<Shared>, sid: &str) -> Self {
        shared.claims().committing.insert(sid.to_owned());
        Self {
            shared,
            sid: sid.to_owned(),
        }
    }
}

impl Drop for CommitHold {
    fn drop(&mut self) {
        self.shared.claims().end_commit(&self.sid);
    }
}
