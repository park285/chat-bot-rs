use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::{
    InMemoryLocker, LockError, MIN_SWEEP_LEN, escape_lock_key_part, normalize_lock_key_part,
};

const KEY: &str = "bot:lock:ask:room-1:thread-1:user-1";

#[test]
fn blank_keys_are_unavailable() {
    let locker = InMemoryLocker::new();
    for key in ["", "  ", "\u{3000}\n"] {
        assert_eq!(
            locker
                .acquire(key, Duration::from_mins(1))
                .map(|guard| guard.is_some()),
            Err(LockError::KeyUnavailable)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn ttl_expiry_is_exclusive_of_the_deadline() {
    let locker = InMemoryLocker::new();
    let first = locker
        .acquire(KEY, Duration::from_millis(1))
        .expect("acquire");
    assert!(first.is_some());
    tokio::time::advance(Duration::from_millis(1) - Duration::from_nanos(1)).await;
    assert!(
        locker
            .acquire(KEY, Duration::from_mins(1))
            .expect("acquire")
            .is_none()
    );
    tokio::time::advance(Duration::from_nanos(1)).await;
    let second = locker
        .acquire(KEY, Duration::from_mins(1))
        .expect("acquire");
    assert!(second.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_stale_guard_never_releases_a_renewed_lock() {
    let locker = InMemoryLocker::new();
    let stale = locker
        .acquire(KEY, Duration::from_millis(1))
        .expect("acquire")
        .expect("held");
    tokio::time::advance(Duration::from_millis(5)).await;
    let renewed = locker
        .acquire(KEY, Duration::from_mins(1))
        .expect("acquire")
        .expect("renewed");
    stale.release();
    assert!(
        locker
            .acquire(KEY, Duration::from_mins(1))
            .expect("acquire")
            .is_none()
    );
    drop(renewed);
    assert!(
        locker
            .acquire(KEY, Duration::from_mins(1))
            .expect("acquire")
            .is_some()
    );
}

#[tokio::test(start_paused = true)]
async fn zero_ttl_holds_until_release() {
    let locker = InMemoryLocker::new();
    let guard = locker
        .acquire(KEY, Duration::ZERO)
        .expect("acquire")
        .expect("held");
    tokio::time::advance(Duration::from_hours(24 * 365)).await;
    assert!(
        locker
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .is_none()
    );
    assert_eq!(guard.key(), KEY);
    guard.release();
    assert!(
        locker
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .is_some()
    );
}

#[tokio::test]
async fn a_panicking_holder_releases_its_lock() {
    let locker = InMemoryLocker::new();
    let holder = locker.clone();
    let task = tokio::spawn(async move {
        let _guard = holder
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .expect("held");
        panic!("handler failed while holding the user lock");
    });
    assert!(task.await.expect_err("task panics").is_panic());
    assert!(
        locker
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .is_some()
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_holder_releases_its_lock() {
    let locker = InMemoryLocker::new();
    let holder = locker.clone();
    let task = tokio::spawn(async move {
        let _guard = holder
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .expect("held");
        tokio::time::sleep(Duration::from_hours(1)).await;
    });
    tokio::task::yield_now().await;
    assert!(
        locker
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .is_none()
    );
    task.abort();
    assert!(task.await.expect_err("task aborted").is_cancelled());
    assert!(
        locker
            .acquire(KEY, Duration::ZERO)
            .expect("acquire")
            .is_some()
    );
}

#[tokio::test(start_paused = true)]
async fn expired_entries_of_leaked_guards_do_not_accumulate() {
    let locker = InMemoryLocker::new();
    for round in 0..50 {
        for index in 0..2_000 {
            let guard = locker
                .acquire(
                    &format!("bot:lock:ask:{round}:{index}"),
                    Duration::from_millis(1),
                )
                .expect("acquire")
                .expect("held");
            std::mem::forget(guard);
        }
        tokio::time::advance(Duration::from_millis(2)).await;
    }
    assert!(
        locker
            .acquire("bot:lock:final", Duration::from_millis(1))
            .expect("acquire")
            .is_some()
    );
    assert!(
        locker.held_entries() <= 2 * 2_000 + MIN_SWEEP_LEN,
        "{}",
        locker.held_entries()
    );
}

#[derive(Default)]
struct Contention {
    holders: AtomicUsize,
    peak: AtomicUsize,
    acquired: AtomicUsize,
}

impl Contention {
    fn try_hold(&self, locker: &InMemoryLocker) {
        let Some(guard) = locker.acquire(KEY, Duration::ZERO).expect("acquire") else {
            return;
        };
        let now = self.holders.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.acquired.fetch_add(1, Ordering::SeqCst);
        self.holders.fetch_sub(1, Ordering::SeqCst);
        drop(guard);
    }
}

#[test]
fn contended_keys_admit_one_holder_at_a_time() {
    let locker = InMemoryLocker::new();
    let contention = Contention::default();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| (0..2_000).for_each(|_| contention.try_hold(&locker)));
        }
    });
    assert_eq!(contention.peak.load(Ordering::SeqCst), 1);
    assert!(contention.acquired.load(Ordering::SeqCst) > 0);
}

#[test]
fn key_parts_are_trimmed_query_escaped_and_fall_back() {
    assert_eq!(escape_lock_key_part("  "), "");
    assert_eq!(escape_lock_key_part(" user 1/2 "), "user+1%2F2");
    assert_eq!(escape_lock_key_part("민수"), "%EB%AF%BC%EC%88%98");
    assert_eq!(normalize_lock_key_part(" ", "thread-root"), "thread-root");
    assert_eq!(normalize_lock_key_part(" 123 ", "room-root"), "123");
    assert_eq!(normalize_lock_key_part("a:b", "room-root"), "a%3Ab");
}

#[tokio::test(start_paused = true)]
async fn an_unrepresentable_deadline_holds_until_release() {
    let locker = InMemoryLocker::new();
    let guard = locker
        .acquire(KEY, Duration::MAX)
        .expect("acquire")
        .expect("held");
    tokio::time::advance(Duration::from_hours(24 * 365)).await;
    assert!(
        locker
            .acquire(KEY, Duration::from_mins(1))
            .expect("acquire")
            .is_none()
    );
    guard.release();
    assert!(
        locker
            .acquire(KEY, Duration::from_mins(1))
            .expect("acquire")
            .is_some()
    );
}

impl InMemoryLocker {
    pub(super) fn held_entries(&self) -> usize {
        self.table().locks.len()
    }
}
