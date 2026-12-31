use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::types::Evaluation;
use super::TtlCache;

fn scored(score: f64) -> Arc<Evaluation> {
    Arc::new(Evaluation {
        score,
        ..Evaluation::default()
    })
}

fn score_of(cache: &TtlCache, key: &str, now: Instant) -> Option<f64> {
    cache.get(key, now).map(|evaluation| evaluation.score)
}

#[test]
fn entries_expire_after_their_ttl() {
    let start = Instant::now();
    let cache = TtlCache::new(2, Duration::from_mins(1));
    cache.set("a".to_owned(), scored(1.0), start);
    assert_eq!(score_of(&cache, "a", start), Some(1.0));
    assert_eq!(score_of(&cache, "a", start + Duration::from_mins(2)), None);
    assert_eq!(cache.entry_count(), 0);
}

#[test]
fn inserting_beyond_capacity_keeps_the_newest_entry() {
    let now = Instant::now();
    let cache = TtlCache::new(1, Duration::from_mins(1));
    cache.set("a".to_owned(), scored(1.0), now);
    cache.set("b".to_owned(), scored(2.0), now);
    assert_eq!(cache.entry_count(), 1);
    assert_eq!(score_of(&cache, "b", now), Some(2.0));
}

#[test]
fn updating_at_capacity_preserves_other_entries() {
    let now = Instant::now();
    for _ in 0..128 {
        let cache = TtlCache::new(2, Duration::from_mins(1));
        cache.set("a".to_owned(), scored(1.0), now);
        cache.set("b".to_owned(), scored(2.0), now);
        cache.set("a".to_owned(), scored(3.0), now);
        assert_eq!(score_of(&cache, "a", now), Some(3.0));
        assert_eq!(score_of(&cache, "b", now), Some(2.0));
    }
}

#[test]
fn expired_entries_are_evicted_before_live_ones() {
    let start = Instant::now();
    let later = start + Duration::from_secs(90);
    let cache = TtlCache::new(2, Duration::from_mins(1));
    cache.set("old".to_owned(), scored(1.0), start);
    cache.set("live".to_owned(), scored(2.0), later);
    cache.set("new".to_owned(), scored(3.0), later);
    assert_eq!(score_of(&cache, "live", later), Some(2.0));
    assert_eq!(score_of(&cache, "new", later), Some(3.0));
    assert_eq!(cache.entry_count(), 2);
}

#[test]
fn overwritten_key_is_not_evicted_by_its_earlier_insertion() {
    let now = Instant::now();
    let cache = TtlCache::new(2, Duration::from_mins(1));
    cache.set("a".to_owned(), scored(1.0), now);
    cache.set("b".to_owned(), scored(2.0), now);
    cache.set("a".to_owned(), scored(3.0), now);
    cache.set("c".to_owned(), scored(4.0), now);
    assert_eq!(score_of(&cache, "a", now), Some(3.0));
    assert_eq!(score_of(&cache, "b", now), None);
    assert_eq!(score_of(&cache, "c", now), Some(4.0));
}

#[test]
fn full_cache_evicts_the_oldest_entries_first() {
    let start = Instant::now();
    let cache = TtlCache::new(32, Duration::from_mins(1));
    for index in 0_u32..64 {
        let at = start + Duration::from_millis(u64::from(index));
        cache.set(index.to_string(), scored(f64::from(index)), at);
    }
    let now = start + Duration::from_millis(64);
    let kept: Vec<u32> = (0_u32..64)
        .filter(|index| score_of(&cache, &index.to_string(), now).is_some())
        .collect();
    assert_eq!(kept, (32_u32..64).collect::<Vec<_>>());
}

impl TtlCache {
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
}
