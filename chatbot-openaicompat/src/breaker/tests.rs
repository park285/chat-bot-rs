use std::time::Duration;

use super::{Breaker, Rejected, State, Verdict};
use chatbot_provider::ai::attempt::Abandonment;
use chatbot_provider::config::Breaker as Settings;

const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

fn breaker(failure_count: u32, half_open_max_requests: u32) -> Breaker {
    Breaker::new(
        "openaicompat.test",
        Settings {
            interval: Duration::from_secs(60),
            open_timeout: OPEN_TIMEOUT,
            failure_count,
            half_open_max_requests,
        },
    )
}

fn state(breaker: &Breaker) -> State {
    breaker.lock().state
}

fn fail(breaker: &Breaker) {
    breaker
        .admit(Abandonment::default())
        .expect("admit")
        .settle(Verdict::Failure);
}

async fn half_open(breaker: &Breaker) {
    fail(breaker);
    assert_eq!(state(breaker), State::Open);
    tokio::time::advance(OPEN_TIMEOUT).await;
}

#[tokio::test(start_paused = true)]
async fn consecutive_failures_open_and_reject() {
    let breaker = breaker(2, 1);
    fail(&breaker);
    assert_eq!(state(&breaker), State::Closed);
    fail(&breaker);
    assert_eq!(state(&breaker), State::Open);
    assert_eq!(breaker.admit(Abandonment::default()).err(), Some(Rejected));
}

#[tokio::test(start_paused = true)]
async fn success_resets_consecutive_failures() {
    let breaker = breaker(2, 1);
    fail(&breaker);
    breaker
        .admit(Abandonment::default())
        .expect("admit")
        .settle(Verdict::Success);
    fail(&breaker);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn interval_forgets_old_failures() {
    let breaker = breaker(2, 1);
    fail(&breaker);
    tokio::time::advance(Duration::from_secs(61)).await;
    fail(&breaker);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn excluded_and_dropped_permits_do_not_count() {
    let breaker = breaker(1, 1);
    breaker
        .admit(Abandonment::default())
        .expect("admit")
        .settle(Verdict::Excluded);
    drop(breaker.admit(Abandonment::default()).expect("admit"));
    assert_eq!(state(&breaker), State::Closed);
    assert_eq!(breaker.lock().consecutive_failures, 0);
}

#[tokio::test(start_paused = true)]
async fn half_open_success_closes() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    let probe = breaker.admit(Abandonment::default()).expect("probe");
    assert_eq!(state(&breaker), State::HalfOpen);
    assert_eq!(breaker.admit(Abandonment::default()).err(), Some(Rejected));
    probe.settle(Verdict::Success);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn half_open_failure_reopens() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    breaker
        .admit(Abandonment::default())
        .expect("probe")
        .settle(Verdict::Failure);
    assert_eq!(state(&breaker), State::Open);
    assert_eq!(breaker.admit(Abandonment::default()).err(), Some(Rejected));
}

#[tokio::test(start_paused = true)]
async fn dropped_probe_releases_half_open_slot() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    drop(breaker.admit(Abandonment::default()).expect("probe"));
    assert_eq!(state(&breaker), State::HalfOpen);
    breaker
        .admit(Abandonment::default())
        .expect("second probe")
        .settle(Verdict::Success);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn stalled_probe_forces_reopen_after_open_timeout() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    let slow = breaker.admit(Abandonment::default()).expect("probe");
    tokio::time::advance(OPEN_TIMEOUT).await;
    assert_eq!(breaker.admit(Abandonment::default()).err(), Some(Rejected));
    assert_eq!(state(&breaker), State::Open);
    slow.settle(Verdict::Success);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn stale_probe_success_yields_to_fresher_failure() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    let stale = breaker.admit(Abandonment::default()).expect("first probe");
    tokio::time::advance(OPEN_TIMEOUT).await;
    assert!(breaker.admit(Abandonment::default()).is_err());
    tokio::time::advance(OPEN_TIMEOUT).await;
    breaker
        .admit(Abandonment::default())
        .expect("fresh probe")
        .settle(Verdict::Failure);
    stale.settle(Verdict::Success);
    assert_eq!(state(&breaker), State::Open);
}

#[tokio::test(start_paused = true)]
async fn old_generation_permit_cannot_settle_current_state() {
    let breaker = breaker(2, 1);
    let old = breaker.admit(Abandonment::default()).expect("old");
    fail(&breaker);
    fail(&breaker);
    assert_eq!(state(&breaker), State::Open);
    tokio::time::advance(OPEN_TIMEOUT).await;
    let probe = breaker.admit(Abandonment::default()).expect("probe");
    old.settle(Verdict::Failure);
    assert_eq!(state(&breaker), State::HalfOpen);
    probe.settle(Verdict::Success);
    assert_eq!(state(&breaker), State::Closed);
}

#[tokio::test(start_paused = true)]
async fn retained_probes_are_bounded() {
    let breaker = breaker(1, 1);
    half_open(&breaker).await;
    let mut held = Vec::new();
    for _ in 0..40 {
        held.push(breaker.admit(Abandonment::default()).expect("probe"));
        tokio::time::advance(OPEN_TIMEOUT).await;
        assert!(breaker.admit(Abandonment::default()).is_err());
        tokio::time::advance(OPEN_TIMEOUT).await;
    }
    assert_eq!(breaker.lock().retained.len(), breaker.retained_capacity());
    drop(held);
}
