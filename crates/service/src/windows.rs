use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

type Key = (String, String);

#[derive(Clone, Default)]
pub struct Windows(Arc<Mutex<HashMap<Key, Instant>>>);

impl Windows {
    pub fn reserve(&self, room: &str, subject: &str, length: Duration) -> Option<Reservation> {
        let key = (room.to_owned(), subject.to_owned());
        let now = Instant::now();
        let expires_at = now + length;
        let mut held = self.lock();
        held.retain(|_, until| *until > now);
        if held.contains_key(&key) {
            return None;
        }
        held.insert(key.clone(), expires_at);
        drop(held);
        Some(Reservation {
            windows: self.clone(),
            key,
            expires_at,
            kept: false,
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Instant>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[must_use]
pub struct Reservation {
    windows: Windows,
    key: Key,
    expires_at: Instant,
    kept: bool,
}

impl Reservation {
    pub fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let mut held = self.windows.lock();
        if held.get(&self.key) == Some(&self.expires_at) {
            held.remove(&self.key);
        }
    }
}
