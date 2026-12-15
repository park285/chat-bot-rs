use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

struct Entry {
    lock: Arc<AsyncMutex<()>>,
    users: usize,
}

type Entries = Arc<Mutex<HashMap<String, Entry>>>;

#[derive(Clone, Default)]
pub struct ClaimLocks {
    entries: Entries,
}

struct Ticket {
    entries: Entries,
    claim_id: String,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.get_mut(&self.claim_id) {
            entry.users -= 1;
            if entry.users == 0 {
                entries.remove(&self.claim_id);
            }
        }
    }
}

pub struct ClaimGuard {
    _held: OwnedMutexGuard<()>,
    _ticket: Ticket,
}

impl ClaimLocks {
    pub async fn lock(&self, claim_id: &str) -> ClaimGuard {
        let (lock, ticket) = self.register(claim_id);
        ClaimGuard {
            _held: lock.lock_owned().await,
            _ticket: ticket,
        }
    }

    pub(in crate::bot::mentioninbox) fn try_lock(&self, claim_id: &str) -> Option<ClaimGuard> {
        let (lock, ticket) = self.register(claim_id);
        Some(ClaimGuard {
            _held: lock.try_lock_owned().ok()?,
            _ticket: ticket,
        })
    }

    fn register(&self, claim_id: &str) -> (Arc<AsyncMutex<()>>, Ticket) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = entries.entry(claim_id.to_owned()).or_insert_with(|| Entry {
            lock: Arc::default(),
            users: 0,
        });
        entry.users += 1;
        let ticket = Ticket {
            entries: Arc::clone(&self.entries),
            claim_id: claim_id.to_owned(),
        };
        (Arc::clone(&entry.lock), ticket)
    }

    pub fn contenders(&self, claim_id: &str) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(claim_id)
            .map_or(0, |entry| entry.users)
    }
}
