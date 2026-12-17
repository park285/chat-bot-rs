use std::time::{Duration, SystemTime};

use iris_client::REPLY_AUTOMATIC_REPLAY_HORIZON;

use super::super::{PREPARE_WINDOW, prepare_expired, retry_expired};
use super::sample_claim;
use crate::mentioninbox::Claim;

fn claim(created_at: SystemTime, first_attempt_at: Option<SystemTime>) -> Claim {
    Claim {
        created_at,
        first_attempt_at,
        attempts: i64::from(first_attempt_at.is_some()),
        ..sample_claim()
    }
}

#[test]
fn retry_window_falls_back_to_created_at() {
    let now = SystemTime::now();
    let hour = Duration::from_hours(1);
    let past = now - REPLY_AUTOMATIC_REPLAY_HORIZON - hour;
    let cases = [
        (
            "no attempt history inside window",
            claim(now - hour, None),
            false,
        ),
        ("no attempt history past window", claim(past, None), true),
        (
            "attempted claim still keyed on first attempt",
            claim(past, Some(now - hour)),
            false,
        ),
    ];
    for (name, claim, want) in cases {
        assert_eq!(retry_expired(&claim, now), want, "{name}");
    }
}

#[test]
fn retry_window_boundary_is_inclusive() {
    let start = SystemTime::now() - Duration::from_hours(200);
    let deadline = start + REPLY_AUTOMATIC_REPLAY_HORIZON;
    let claim = claim(start, None);
    assert!(!retry_expired(&claim, deadline - Duration::from_millis(1)));
    assert!(retry_expired(&claim, deadline));
    assert!(retry_expired(&claim, deadline + Duration::from_millis(1)));
}

#[test]
fn prepare_window_is_much_shorter_than_retry_window() {
    assert!(PREPARE_WINDOW < REPLY_AUTOMATIC_REPLAY_HORIZON);
    let now = SystemTime::now();
    let minute = Duration::from_mins(1);
    let cases = [
        ("inside window", claim(now - minute, None), false),
        (
            "past window",
            claim(now - PREPARE_WINDOW - minute, None),
            true,
        ),
        ("exact deadline", claim(now - PREPARE_WINDOW, None), true),
    ];
    for (name, claim, want) in cases {
        assert_eq!(prepare_expired(&claim, now), want, "{name}");
    }
}
