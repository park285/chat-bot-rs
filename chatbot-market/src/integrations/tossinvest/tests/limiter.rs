use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::time::Instant;

use super::super::limiter::{Limiter, Limiters, MAX_COOLDOWN, MAX_WAIT};
use super::super::operation::ApiGroup;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    pairs
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_static(name),
                HeaderValue::from_str(value).expect("fixture header value"),
            )
        })
        .collect()
}

#[test]
fn official_groups_use_published_request_rates() {
    let limiters = Limiters::official();
    let interval = |group| limiters.get(group).interval;
    assert_eq!(interval(ApiGroup::OAuth), Duration::from_millis(200));
    assert_eq!(interval(ApiGroup::Stock), Duration::from_millis(200));
    assert_eq!(interval(ApiGroup::StockAll), Duration::from_secs(1));
    assert_eq!(
        interval(ApiGroup::MarketInfo),
        Duration::from_nanos(333_333_334)
    );
    assert_eq!(
        interval(ApiGroup::MarketData),
        Duration::from_nanos(66_666_667)
    );
    assert_eq!(
        interval(ApiGroup::MarketDataChart),
        Duration::from_millis(50)
    );
}

#[tokio::test(start_paused = true)]
async fn calls_are_paced_by_the_group_interval() {
    let limiter = Limiter::per_second(5);
    let started = Instant::now();
    for _ in 0..3 {
        limiter
            .acquire()
            .await
            .expect("pacing stays within the wait budget");
    }
    assert_eq!(started.elapsed(), Duration::from_millis(400));
}

#[tokio::test(start_paused = true)]
async fn abandoned_wait_does_not_consume_a_slot() {
    let limiter = Limiter::per_second(1);
    limiter.acquire().await.expect("first call is immediate");
    let started = Instant::now();
    let abandoned = tokio::time::timeout(Duration::from_millis(100), limiter.acquire()).await;
    assert!(abandoned.is_err());
    limiter
        .acquire()
        .await
        .expect("next slot stays within the wait budget");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn observed_cooldown_reaches_a_call_already_waiting() {
    let limiter = Limiter::per_second(5);
    limiter.acquire().await.expect("first call is immediate");
    let started = Instant::now();
    let (waited, ()) = tokio::join!(limiter.acquire(), async {
        tokio::task::yield_now().await;
        limiter.observe(
            StatusCode::SERVICE_UNAVAILABLE,
            &headers(&[("retry-after", "5")]),
        );
    });
    waited.expect("cooldown stays within the wait budget");
    assert_eq!(started.elapsed(), Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn rate_limit_without_hint_cools_down_for_one_second() {
    let limiter = Limiter::per_second(20);
    limiter.observe(StatusCode::TOO_MANY_REQUESTS, &HeaderMap::new());
    let started = Instant::now();
    limiter.acquire().await.expect("default cooldown is short");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn exhausted_quota_waits_for_the_reset_hint() {
    let limiter = Limiter::per_second(20);
    let quota = headers(&[
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "7"),
        ("retry-after", "2"),
    ]);
    limiter.observe(StatusCode::OK, &quota);
    let started = Instant::now();
    limiter
        .acquire()
        .await
        .expect("reset hint stays within the wait budget");
    assert_eq!(started.elapsed(), Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn oversized_cooldown_is_capped_and_reported_without_waiting() {
    for hint in [
        headers(&[("retry-after", "9223372037")]),
        headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "9223372037"),
        ]),
    ] {
        let limiter = Limiter::per_second(5);
        limiter.observe(StatusCode::TOO_MANY_REQUESTS, &hint);
        let started = Instant::now();
        let throttled = limiter
            .acquire()
            .await
            .expect_err("cooldown exceeds the wait budget");
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(
            throttled.wait > MAX_WAIT && throttled.wait <= MAX_COOLDOWN,
            "{throttled:?}"
        );
    }
}
