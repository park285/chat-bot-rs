use std::time::Duration;

use tokio::time::Instant;

use super::{BASE_ID, FakeTransport, accepted, not_sent, retryable};
use crate::bot::irisreply::{DeliveryError, RetryPolicy, Sender, TextReply};
use crate::bot::types::ReplyCommand;

fn reply() -> TextReply {
    TextReply::plain(&ReplyCommand {
        room_id: "100".to_owned(),
        message: "hello".to_owned(),
        client_request_id: BASE_ID.to_owned(),
        ..ReplyCommand::default()
    })
}

#[test]
fn default_schedule_doubles_and_caps() {
    let policy = RetryPolicy::DEFAULT;
    let delays: Vec<_> = (0..8)
        .map(|attempt| policy.delay(attempt, Duration::ZERO))
        .collect();
    let millis = [200, 400, 800, 1_600, 3_200, 5_000, 5_000, 5_000].map(Duration::from_millis);
    assert_eq!(delays, millis);
    assert_eq!(
        policy.delay(u32::MAX, Duration::ZERO),
        Duration::from_secs(5)
    );
    assert_eq!(policy.max_attempts(), 7);
}

#[test]
fn retry_after_overrides_only_upwards_and_stays_capped() {
    let policy = RetryPolicy::DEFAULT;
    assert_eq!(
        policy.delay(0, Duration::from_secs(3)),
        Duration::from_secs(3)
    );
    assert_eq!(
        policy.delay(3, Duration::from_millis(100)),
        Duration::from_millis(1_600)
    );
    assert_eq!(
        policy.delay(0, Duration::from_hours(1)),
        Duration::from_secs(5)
    );
}

#[test]
fn policy_normalizes_degenerate_bounds() {
    let policy = RetryPolicy::new(0, Duration::from_secs(2), Duration::from_secs(1));
    assert_eq!(policy.max_attempts(), 1);
    assert_eq!(policy.delay(4, Duration::ZERO), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn transient_failures_stop_after_the_attempt_budget() {
    let sender = Sender::new(FakeTransport::with((0..10).map(|_| Err(not_sent())), []));
    let started = Instant::now();
    let error = sender
        .send_text(&reply(), None)
        .await
        .expect_err("exhausted");
    assert!(matches!(error, DeliveryError::Admission(_)));
    assert!(error.is_retryable());
    assert_eq!(sender.transport().sent().len(), 7);
    assert_eq!(started.elapsed(), Duration::from_millis(11_200));
}

#[tokio::test(start_paused = true)]
async fn transient_error_without_proof_of_non_delivery_is_not_retried() {
    let sender = Sender::new(FakeTransport::with(
        [
            Err(retryable(Duration::from_secs(4))),
            Ok(accepted("handoff_completed", "req-1")),
        ],
        [],
    ));
    let error = sender.send_text(&reply(), None).await.expect_err("unknown");
    assert!(!error.is_retryable());
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn single_attempt_policy_never_retries() {
    let sender = Sender::new(FakeTransport::with(
        [
            Err(retryable(Duration::ZERO)),
            Ok(accepted("handoff_completed", "req-1")),
        ],
        [],
    ))
    .with_retry(RetryPolicy::new(1, Duration::ZERO, Duration::ZERO));
    assert!(sender.send_text(&reply(), None).await.is_err());
    assert_eq!(sender.transport().sent().len(), 1);
}
