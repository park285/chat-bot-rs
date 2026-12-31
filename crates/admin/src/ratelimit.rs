use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_TRACKED_IDENTITIES: usize = 4096;

pub struct RateLimiter {
    limit: u64,
    window: Duration,
    slots: Mutex<HashMap<String, Slot>>,
}

struct Slot {
    started: Instant,
    count: u64,
}

impl RateLimiter {
    pub fn new(limit: u64, window: Duration) -> Option<Self> {
        (limit > 0 && !window.is_zero()).then(|| Self {
            limit,
            window,
            slots: Mutex::default(),
        })
    }

    pub(crate) fn allow(&self, identity: &str) -> bool {
        self.allow_at(identity, Instant::now())
    }

    pub const fn retry_after_seconds(&self) -> u64 {
        let whole = self.window.as_secs();
        if self.window.subsec_nanos() == 0 {
            whole
        } else {
            whole + 1
        }
    }

    pub(super) fn allow_at(&self, identity: &str, now: Instant) -> bool {
        let identity = identity.trim();
        if identity.is_empty() {
            return false;
        }
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = slots.get_mut(identity) {
            if now.saturating_duration_since(slot.started) >= self.window {
                slot.started = now;
                slot.count = 0;
            }
            if slot.count >= self.limit {
                return false;
            }
            slot.count += 1;
            return true;
        }
        if slots.len() >= MAX_TRACKED_IDENTITIES {
            slots.retain(|_, slot| now.saturating_duration_since(slot.started) < self.window);
            if slots.len() >= MAX_TRACKED_IDENTITIES {
                return false;
            }
        }
        slots.insert(
            identity.to_owned(),
            Slot {
                started: now,
                count: 1,
            },
        );
        true
    }

    #[cfg(test)]
    pub(super) fn tracked(&self) -> usize {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}
