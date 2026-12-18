use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_IDENTITIES: usize = 10_000;
const MIN_ENTRY_TTL: Duration = Duration::from_mins(2);

pub struct RateLimiter {
    limit: u64,
    window: Duration,
    entry_ttl: Duration,
    capacity: usize,
    windows: Mutex<Windows>,
}

#[derive(Default)]
struct Windows {
    slots: HashMap<String, Slot>,
    recency: BTreeMap<u64, String>,
    next_stamp: u64,
}

struct Slot {
    started: Instant,
    last_seen: Instant,
    count: u64,
    stamp: u64,
}

impl RateLimiter {
    pub fn new(limit: u64, window: Duration) -> Option<Self> {
        Self::bounded(limit, window, MAX_IDENTITIES)
    }

    pub(super) fn bounded(limit: u64, window: Duration, capacity: usize) -> Option<Self> {
        (limit > 0 && !window.is_zero() && capacity > 0).then(|| Self {
            limit,
            window,
            entry_ttl: window.max(MIN_ENTRY_TTL),
            capacity,
            windows: Mutex::default(),
        })
    }

    pub fn allow(&self, identity: &str) -> bool {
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
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        windows.prune(now, self.entry_ttl);
        let slot = windows.touch(identity, now, self.capacity);
        if now.saturating_duration_since(slot.started) >= self.window {
            slot.started = now;
            slot.count = 0;
        }
        if slot.count >= self.limit {
            return false;
        }
        slot.count += 1;
        true
    }

    #[cfg(test)]
    pub(super) fn tracked(&self) -> usize {
        self.windows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .slots
            .len()
    }
}

impl Windows {
    fn prune(&mut self, now: Instant, ttl: Duration) {
        while let Some(entry) = self.recency.first_entry() {
            let expired = self
                .slots
                .get(entry.get())
                .is_none_or(|slot| now.saturating_duration_since(slot.last_seen) >= ttl);
            if !expired {
                return;
            }
            self.slots.remove(&entry.remove());
        }
    }

    fn touch(&mut self, identity: &str, now: Instant, capacity: usize) -> &mut Slot {
        let stamp = self.next_stamp;
        self.next_stamp += 1;
        if let Some(previous) = self.slots.get(identity).map(|slot| slot.stamp) {
            self.recency.remove(&previous);
        } else if self.slots.len() >= capacity
            && let Some((_, oldest)) = self.recency.pop_first()
        {
            self.slots.remove(&oldest);
        }
        self.recency.insert(stamp, identity.to_owned());
        let slot = self.slots.entry(identity.to_owned()).or_insert(Slot {
            started: now,
            last_seen: now,
            count: 0,
            stamp,
        });
        slot.stamp = stamp;
        slot.last_seen = now;
        slot
    }
}
