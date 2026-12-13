#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::time::Instant;

use crate::bot::image::observed::escape_key_part;

const MIN_SWEEP_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum LockError {
    #[error("user lock key unavailable")]
    KeyUnavailable,
}

pub fn normalize_lock_key_part(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    escape_lock_key_part(if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    })
}

pub fn escape_lock_key_part(raw: &str) -> String {
    escape_key_part(raw)
}

struct Held {
    token: u64,
    expires_at: Option<Instant>,
}

impl Held {
    fn live(&self, now: Instant) -> bool {
        self.expires_at.is_none_or(|expires_at| now < expires_at)
    }
}

struct Table {
    locks: HashMap<String, Held>,
    issued: u64,
    sweep_at: usize,
}

impl Table {
    fn sweep_if_grown(&mut self, now: Instant) {
        if self.locks.len() < self.sweep_at {
            return;
        }
        self.locks.retain(|_, held| held.live(now));
        self.sweep_at = MIN_SWEEP_LEN.max(self.locks.len().saturating_mul(2));
    }

    fn release(&mut self, key: &str, token: u64) {
        if self.locks.get(key).is_some_and(|held| held.token == token) {
            self.locks.remove(key);
        }
    }
}

#[derive(Clone)]
pub struct InMemoryLocker {
    table: Arc<Mutex<Table>>,
}

impl Default for InMemoryLocker {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryLocker {
    pub fn new() -> Self {
        Self {
            table: Arc::new(Mutex::new(Table {
                locks: HashMap::new(),
                issued: 0,
                sweep_at: MIN_SWEEP_LEN,
            })),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<LockGuard>, LockError> {
        if key.trim().is_empty() {
            return Err(LockError::KeyUnavailable);
        }
        let now = Instant::now();
        let mut table = self.table();
        table.sweep_if_grown(now);
        if table.locks.get(key).is_some_and(|held| held.live(now)) {
            return Ok(None);
        }
        table.issued += 1;
        let token = table.issued;
        let expires_at = (!ttl.is_zero()).then(|| now.checked_add(ttl)).flatten();
        table
            .locks
            .insert(key.to_owned(), Held { token, expires_at });
        Ok(Some(LockGuard {
            table: Arc::clone(&self.table),
            key: key.to_owned(),
            token,
        }))
    }

    pub fn is_locked(&self, key: &str) -> bool {
        let now = Instant::now();
        self.table()
            .locks
            .get(key)
            .is_some_and(|held| held.live(now))
    }

    #[cfg(test)]
    fn held_entries(&self) -> usize {
        self.table().locks.len()
    }
}

#[must_use = "the lock is released when the guard is dropped"]
pub struct LockGuard {
    table: Arc<Mutex<Table>>,
    key: String,
    token: u64,
}

impl LockGuard {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn release(self) {
        drop(self);
    }
}

impl fmt::Debug for LockGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LockGuard")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        self.table
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .release(&self.key, self.token);
    }
}
