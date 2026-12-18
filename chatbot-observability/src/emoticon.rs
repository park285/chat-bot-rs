use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::Metrics;
use super::family::{CounterVec, HistogramVec};
use super::labels::{CachePath, Eviction, LoadOutcome, Lookup};
use super::text::{self, Family};

pub trait Observer: Send + Sync {
    fn observe_emoticon_lookup(&self, path: CachePath, result: Lookup);

    fn observe_emoticon_eviction(&self, reason: Eviction);

    fn observe_emoticon_cache_state(&self, entries: usize, bytes: usize);

    fn observe_emoticon_load(&self, path: CachePath, outcome: LoadOutcome, elapsed: Duration);
}

const LOAD_BUCKETS: [f64; 13] = [
    0.00001, 0.00005, 0.0001, 0.0005, 0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0,
];

const ENTRIES: Family = Family::gauge(
    "chat_bot_emoticon_cache_entries",
    "Current number of entries stored in emoticon in-memory LRU cache.",
);
const BYTES: Family = Family::gauge(
    "chat_bot_emoticon_cache_bytes",
    "Current total image payload bytes stored in emoticon in-memory LRU cache.",
);

#[derive(Clone, Copy, Default)]
struct CacheState {
    entries: usize,
    bytes: usize,
}

pub(super) struct Emoticon {
    lookups: CounterVec<(CachePath, Lookup)>,
    evictions: CounterVec<(Eviction,)>,
    loads: HistogramVec<(CachePath, LoadOutcome)>,
    state: Mutex<CacheState>,
}

impl Default for Emoticon {
    fn default() -> Self {
        Self {
            lookups: CounterVec::new(
                "chat_bot_emoticon_cache_requests_total",
                "Total emoticon image cache lookups by path and result.",
            ),
            evictions: CounterVec::new(
                "chat_bot_emoticon_cache_evictions_total",
                "Total emoticon image cache evictions by reason.",
            ),
            loads: HistogramVec::new(
                "chat_bot_emoticon_load_duration_seconds",
                "Emoticon image load duration in seconds by path and outcome.",
                &LOAD_BUCKETS,
            ),
            state: Mutex::new(CacheState::default()),
        }
    }
}

impl Emoticon {
    pub fn write(&self, out: &mut String) {
        self.lookups.write(out);
        self.evictions.write(out);
        self.loads.write(out);
        let state = *self.state.lock().unwrap_or_else(PoisonError::into_inner);
        text::gauge(out, &ENTRIES, &state.entries.to_string());
        text::gauge(out, &BYTES, &state.bytes.to_string());
    }
}

impl Observer for Metrics {
    fn observe_emoticon_lookup(&self, path: CachePath, result: Lookup) {
        self.emoticon.lookups.add((path, result), 1);
    }

    fn observe_emoticon_eviction(&self, reason: Eviction) {
        self.emoticon.evictions.add((reason,), 1);
    }

    fn observe_emoticon_cache_state(&self, entries: usize, bytes: usize) {
        *self
            .emoticon
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = CacheState { entries, bytes };
    }

    fn observe_emoticon_load(&self, path: CachePath, outcome: LoadOutcome, elapsed: Duration) {
        self.emoticon
            .loads
            .observe((path, outcome), elapsed.as_secs_f64());
    }
}
