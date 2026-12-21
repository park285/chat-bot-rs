use std::sync::Arc;

use cache::sieve::{Admit as CacheAdmit, EvictionReport, InsertOptions, Limits, SieveCache};

use super::{CachePath, Eviction, Lookup, Observer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub generation: u64,
    pub file: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub data: Arc<[u8]>,
    pub content_type: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatsSnapshot {
    pub hits: u64,
    pub misses: u64,
    pub evictions_count: u64,
    pub evictions_bytes: u64,
    pub entries: usize,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admit {
    EvictingOlder,
    OnlyIfRoom,
}

const fn cache_admit(admit: Admit) -> CacheAdmit {
    match admit {
        Admit::EvictingOlder => CacheAdmit::Evict,
        Admit::OnlyIfRoom => CacheAdmit::OnlyIfRoom,
    }
}

pub struct ImageCache {
    observer: Option<Arc<dyn Observer>>,
    cache: SieveCache<Key, Image>,
    stats: StatsSnapshot,
}

impl ImageCache {
    pub fn new(max_bytes: usize, max_entries: usize, observer: Option<Arc<dyn Observer>>) -> Self {
        Self {
            observer,
            cache: SieveCache::new(Limits::with_bytes(max_entries.max(1), max_bytes.max(1))),
            stats: StatsSnapshot::default(),
        }
    }

    pub fn lookup(&mut self, key: Key, path: CachePath) -> Option<Image> {
        let found = self.cache.get(&key).cloned();
        let result = if found.is_some() {
            self.stats.hits += 1;
            Lookup::Hit
        } else {
            self.stats.misses += 1;
            Lookup::Miss
        };
        if let Some(observer) = &self.observer {
            observer.observe_emoticon_lookup(path, result);
        }
        found
    }

    pub fn peek(&mut self, key: Key) -> Option<Image> {
        self.cache.peek_quiet(&key).cloned()
    }

    pub fn store(&mut self, key: Key, image: Image, admit: Admit) -> bool {
        let size = image.data.len();
        let outcome = self.cache.insert_with(
            key,
            image,
            InsertOptions::with_admit(size, cache_admit(admit)),
        );
        self.stats.evictions_bytes += outcome.evicted.by_bytes;
        self.stats.evictions_count += outcome.evicted.by_count;
        if let Some(observer) = &self.observer {
            if outcome.stored || outcome.replaced || outcome.evicted.total_evicted() > 0 {
                observer.observe_emoticon_cache_state(self.cache.len(), self.cache.bytes());
            }
            report_evictions(observer.as_ref(), outcome.evicted);
        }
        outcome.stored
    }

    pub fn evict_generation(&mut self, generation: u64) {
        let removed = self.cache.retain(|key, _| key.generation != generation);
        if !removed.is_empty()
            && let Some(observer) = &self.observer
        {
            observer.observe_emoticon_cache_state(self.cache.len(), self.cache.bytes());
        }
    }

    pub fn is_full(&self) -> bool {
        self.cache.is_full()
    }

    pub fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            entries: self.cache.len(),
            bytes: self.cache.bytes(),
            ..self.stats
        }
    }
}

fn report_evictions(observer: &dyn Observer, evicted: EvictionReport) {
    for _ in 0..evicted.by_bytes {
        observer.observe_emoticon_eviction(Eviction::Bytes);
    }
    for _ in 0..evicted.by_count {
        observer.observe_emoticon_eviction(Eviction::Count);
    }
}
