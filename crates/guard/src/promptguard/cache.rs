use std::sync::Arc;
use std::time::{Duration, Instant};

use cache::concurrent::ConcurrentSieveCache;
use cache::sieve::Limits;

use super::types::Evaluation;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct TtlCache {
    entries: ConcurrentSieveCache<String, Arc<Evaluation>>,
}

impl TtlCache {
    pub fn new(max_size: usize, ttl: Duration) -> Self {
        Self {
            entries: ConcurrentSieveCache::new(Limits::with_ttl(max_size.max(1), ttl)),
        }
    }

    pub fn get(&self, key: &str, now: Instant) -> Option<Arc<Evaluation>> {
        self.entries.get_cloned_at(key, now)
    }

    pub fn set(&self, key: String, value: Arc<Evaluation>, now: Instant) {
        let _ = self.entries.insert_at(key, value, now);
    }

    #[cfg(test)]
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
}
