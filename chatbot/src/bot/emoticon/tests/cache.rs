use std::sync::Arc;

use super::support::Recorder;
use crate::bot::emoticon::CachePath;
use crate::bot::emoticon::cache::{Admit, Image, ImageCache, Key};

fn image(byte: u8, len: usize) -> Image {
    Image {
        data: vec![byte; len].into(),
        content_type: "image/jpeg",
    }
}

const fn key(generation: u64, file: usize) -> Key {
    Key { generation, file }
}

#[test]
fn entry_and_byte_limits_evict_the_least_recently_used_entry() {
    let recorder = Arc::new(Recorder::default());
    let mut cache = ImageCache::new(250, 2, Some(recorder.clone()));
    let admitted = [
        cache.store(key(1, 0), image(b'A', 80), Admit::EvictingOlder),
        cache.store(key(1, 1), image(b'B', 80), Admit::EvictingOlder),
        cache.peek(key(1, 0)).is_some(),
        cache.store(key(1, 2), image(b'C', 80), Admit::EvictingOlder),
        cache.lookup(key(1, 1), CachePath::Prewarm).is_some(),
        cache.lookup(key(1, 0), CachePath::Request).is_some(),
        cache.store(key(1, 3), image(b'D', 200), Admit::EvictingOlder),
    ];
    assert_eq!(admitted, [true, true, true, true, false, true, true]);
    let snapshot = cache.snapshot();
    assert_eq!((snapshot.entries, snapshot.bytes), (1, 200));
    let seen = recorder.take();
    assert_eq!(
        (
            seen.evictions.get("count").copied(),
            seen.evictions.get("bytes").copied(),
            seen.state,
            seen.lookups.get("prewarm:miss").copied(),
            seen.lookups.get("request:hit").copied(),
        ),
        (Some(1), Some(2), (1, 200), Some(1), Some(1))
    );
}

#[test]
fn oversized_and_empty_images_are_never_admitted() {
    let mut cache = ImageCache::new(100, 4, None);
    assert!(!cache.store(key(1, 0), image(b'A', 101), Admit::EvictingOlder));
    assert!(!cache.store(key(1, 1), image(b'A', 0), Admit::EvictingOlder));
    assert_eq!(cache.snapshot().entries, 0);
}

#[test]
fn admission_without_eviction_keeps_existing_entries() {
    let mut cache = ImageCache::new(100, 2, None);
    assert!(cache.store(key(1, 0), image(b'A', 60), Admit::OnlyIfRoom));
    assert!(!cache.store(key(1, 1), image(b'B', 60), Admit::OnlyIfRoom));
    assert!(cache.peek(key(1, 0)).is_some());
    assert!(cache.store(key(1, 2), image(b'C', 40), Admit::OnlyIfRoom));
    assert!(cache.is_full());
}

#[test]
fn evicting_a_generation_keeps_other_generations() {
    let mut cache = ImageCache::new(1000, 10, None);
    for file in 0..3 {
        assert!(cache.store(key(1, file), image(b'A', 10), Admit::EvictingOlder));
        assert!(cache.store(key(2, file), image(b'B', 10), Admit::EvictingOlder));
    }
    cache.evict_generation(1);
    let snapshot = cache.snapshot();
    assert_eq!((snapshot.entries, snapshot.bytes), (3, 30));
    assert_eq!(cache.peek(key(1, 0)), None);
    assert!(cache.peek(key(2, 0)).is_some());
}

#[test]
fn replacing_a_key_does_not_double_count_bytes() {
    let mut cache = ImageCache::new(100, 4, None);
    assert!(cache.store(key(1, 0), image(b'A', 40), Admit::EvictingOlder));
    assert!(cache.store(key(1, 0), image(b'B', 50), Admit::EvictingOlder));
    let snapshot = cache.snapshot();
    assert_eq!((snapshot.entries, snapshot.bytes), (1, 50));
}

#[test]
fn many_insertions_keep_the_cache_within_its_limits() {
    let mut cache = ImageCache::new(4096, 64, None);
    for file in 0..20_000 {
        let len = 1 + file % 300;
        let stored = cache.store(key(1, file), image(b'x', len), Admit::EvictingOlder);
        assert!(stored);
        let snapshot = cache.snapshot();
        assert!(
            snapshot.entries <= 64 && snapshot.bytes <= 4096,
            "{snapshot:?}"
        );
    }
}

#[test]
fn sieve_retains_hot_entries_during_one_shot_scan() {
    let mut cache = ImageCache::new(1000, 3, None);
    assert!(cache.store(key(1, 0), image(b'H', 50), Admit::EvictingOlder));
    assert!(cache.store(key(1, 1), image(b'A', 50), Admit::EvictingOlder));
    assert!(cache.store(key(1, 2), image(b'B', 50), Admit::EvictingOlder));
    assert!(cache.lookup(key(1, 0), CachePath::Request).is_some());
    assert!(cache.store(key(1, 3), image(b'C', 50), Admit::EvictingOlder));
    assert!(cache.peek(key(1, 0)).is_some());
    assert!(cache.peek(key(1, 1)).is_none());
}

#[test]
fn sieve_handles_hand_eviction_wraparound_and_only_if_room_replacement() {
    let mut cache = ImageCache::new(100, 3, None);
    let stored = [
        cache.store(key(1, 0), image(b'A', 30), Admit::EvictingOlder),
        cache.store(key(1, 1), image(b'B', 30), Admit::EvictingOlder),
        cache.store(key(2, 0), image(b'C', 30), Admit::EvictingOlder),
        cache.lookup(key(1, 0), CachePath::Request).is_some(),
        cache.lookup(key(1, 1), CachePath::Request).is_some(),
        cache.lookup(key(2, 0), CachePath::Request).is_some(),
        cache.store(key(2, 1), image(b'D', 30), Admit::EvictingOlder),
    ];
    let after_wrap = cache.snapshot().entries;
    cache.evict_generation(1);
    let after_evict = cache.snapshot().entries;
    let rejected = cache.store(key(2, 0), image(b'Z', 80), Admit::OnlyIfRoom);
    let kept_len = cache.peek(key(2, 0)).map(|img| img.data.len());
    assert_eq!(
        (stored, after_wrap, after_evict, rejected, kept_len),
        ([true; 7], 3, 2, false, Some(30))
    );
}
