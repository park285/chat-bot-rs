use std::num::NonZeroUsize;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::{Admission, DEFAULT_RATE_WINDOW, RateLimiter};

fn limiter(limit: usize) -> RateLimiter {
    RateLimiter::new(
        NonZeroUsize::new(limit).expect("limit"),
        DEFAULT_RATE_WINDOW,
    )
}

#[test]
fn sliding_window_admits_after_the_oldest_hit_expires() {
    let limiter = limiter(2);
    let start = Instant::now();
    assert_eq!(limiter.admit("r", "u", start), Admission::Allowed);
    assert_eq!(
        limiter.admit("r", "u", start + Duration::from_secs(10)),
        Admission::Allowed
    );
    assert_eq!(
        limiter.admit("r", "u", start + Duration::from_secs(20)),
        Admission::Limited {
            retry_after: Duration::from_secs(40)
        }
    );
    assert_eq!(
        limiter.admit("r", "other", start + Duration::from_secs(20)),
        Admission::Allowed
    );
    assert_eq!(
        limiter.admit("r", "u", start + Duration::from_secs(60)),
        Admission::Allowed
    );
    assert_eq!(
        limiter.admit("r", "u", start + Duration::from_secs(61)),
        Admission::Limited {
            retry_after: Duration::from_secs(9)
        }
    );
}

#[test]
fn a_released_admission_frees_only_its_own_slot() {
    let limiter = limiter(2);
    let start = Instant::now();
    let second = start + Duration::from_secs(10);
    let third = start + Duration::from_secs(20);
    assert_eq!(limiter.admit("r", "u", start), Admission::Allowed);
    assert_eq!(limiter.admit("r", "u", second), Admission::Allowed);
    limiter.release("r", "other", second);
    limiter.release("r", "u", third);
    let refused = Admission::Limited {
        retry_after: Duration::from_secs(40),
    };
    assert_eq!(limiter.admit("r", "u", third), refused);
    limiter.release("r", "u", second);
    assert_eq!(limiter.admit("r", "u", third), Admission::Allowed);
    assert_eq!(limiter.admit("r", "u", third), refused);
    limiter.release("r", "u", start);
    limiter.release("r", "u", third);
    assert_eq!(limiter.tracked(), 0);
}

#[test]
fn unknown_or_empty_user_falls_back_to_the_room() {
    let limiter = limiter(1);
    let now = Instant::now();
    let allowed: Vec<bool> = [
        ("room", "unknown"),
        ("room", "  "),
        ("room", "UNKNOWN"),
        ("other", "unknown"),
        ("room", " real "),
        ("other-room", "real"),
    ]
    .into_iter()
    .map(|(room, user)| limiter.admit(room, user, now) == Admission::Allowed)
    .collect();
    assert_eq!(allowed, vec![true, false, false, true, true, false]);
}

#[test]
fn concurrent_burst_admits_exactly_the_limit() {
    let limiter = limiter(2);
    let now = Instant::now();
    let allowed = AtomicUsize::new(0);
    let start = Barrier::new(32);
    std::thread::scope(|scope| {
        for _ in 0..32 {
            scope.spawn(|| {
                start.wait();
                let admitted = limiter.admit("room", "user", now) == Admission::Allowed;
                allowed.fetch_add(usize::from(admitted), Ordering::Relaxed);
            });
        }
    });
    assert_eq!(allowed.into_inner(), 2);
}

#[test]
fn a_full_table_keeps_limited_subjects_and_turns_newcomers_away() {
    let limiter = limiter(1);
    let start = Instant::now();
    assert_eq!(limiter.admit("room", "limited", start), Admission::Allowed);
    for index in 1..4096 {
        let user = format!("user-{index}");
        assert_eq!(limiter.admit("room", &user, start), Admission::Allowed);
    }
    let later = start + Duration::from_secs(1);
    assert_eq!(
        limiter.admit("room", "newcomer", later),
        Admission::Limited {
            retry_after: Duration::from_secs(59)
        }
    );
    assert_eq!(
        limiter.admit("room", "limited", later),
        Admission::Limited {
            retry_after: Duration::from_secs(59)
        }
    );
    assert_eq!(
        limiter.admit("room", "newcomer", start + DEFAULT_RATE_WINDOW),
        Admission::Allowed
    );
}

#[test]
fn tracked_subjects_stay_bounded_under_many_distinct_users() {
    let limiter = limiter(2);
    let start = Instant::now();
    let budget = Instant::now();
    for index in 0..200_000_u64 {
        let user = format!("user-{index}");
        let _ = limiter.admit("room", &user, start + Duration::from_millis(index));
        assert!(limiter.tracked() <= 4096);
    }
    assert!(
        budget.elapsed() < Duration::from_secs(20),
        "{:?}",
        budget.elapsed()
    );
}
