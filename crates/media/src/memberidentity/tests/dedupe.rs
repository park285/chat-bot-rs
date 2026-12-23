use std::sync::{Arc, PoisonError};
use std::thread;

use super::super::{DEDUPER_CAPACITY, NicknameEventDeduper};

const WORKERS: usize = 16;
const PER_WORKER: usize = 2000;

fn key(index: usize) -> i64 {
    i64::try_from(index).expect("index fits in i64")
}

fn mark(deduper: &NicknameEventDeduper, index: usize) -> bool {
    deduper.mark_unseen(key(index), key(index), &format!("message:{index}"))
}

fn size(deduper: &NicknameEventDeduper) -> usize {
    let events = deduper
        .events
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    assert_eq!(events.seen.len(), events.order.len());
    events.seen.len()
}

fn contains(deduper: &NicknameEventDeduper, index: usize) -> bool {
    let events = deduper
        .events
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    events.seen.contains_key(&(key(index), key(index)))
}

#[test]
fn deduper_stays_at_capacity_once_saturated() {
    let deduper = NicknameEventDeduper::default();
    for index in 0..DEDUPER_CAPACITY + 1000 {
        mark(&deduper, index);
        assert!(size(&deduper) <= DEDUPER_CAPACITY, "{index}");
    }
    assert_eq!(size(&deduper), DEDUPER_CAPACITY);
}

#[test]
fn recent_key_is_still_a_duplicate_near_capacity() {
    let deduper = NicknameEventDeduper::default();
    for index in 0..DEDUPER_CAPACITY - 1 {
        mark(&deduper, index);
    }
    assert!(deduper.mark_unseen(7777, 7777, "message:first"));
    assert!(!deduper.mark_unseen(7777, 7777, "message:second"));
    assert!(deduper.mark_unseen(7777, 7777, "message:first"));
    assert_eq!(size(&deduper), DEDUPER_CAPACITY);
}

#[test]
fn overflow_evicts_the_oldest_key_first() {
    let deduper = NicknameEventDeduper::default();
    for index in 0..=DEDUPER_CAPACITY {
        mark(&deduper, index);
    }
    assert!(!contains(&deduper, 0));
    assert!(contains(&deduper, 1));
}

#[test]
fn concurrent_marks_stay_bounded() {
    let deduper = Arc::new(NicknameEventDeduper::default());
    let workers: Vec<_> = (0..WORKERS)
        .map(|worker| {
            let deduper = Arc::clone(&deduper);
            thread::spawn(move || {
                for index in 0..PER_WORKER {
                    mark(&deduper, worker * PER_WORKER + index);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("worker finished");
    }
    assert_eq!(size(&deduper), DEDUPER_CAPACITY);
}
