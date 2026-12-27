use std::future::ready;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chatbot_platform::digest::log_ref;
use chatbot_state::testsupport::logs::Logs;
use iris_client::{
    ErrorKind, HttpError, REPLY_FAILURE_REASON_ROOM_NOT_JOINED, ReplyStatusSnapshot,
};
use tokio::time::Instant;

use super::{BASE_ID, FakeTransport, accepted, not_sent, permanent, retryable, status};
use crate::irisreply::{
    DeliveryError, DeliveryOutcome, RetryPolicy, Sender, TextReply, TransportError, Unconfirmed,
};
use crate::types::{Handoff, HandoffGuard, ImageReplyCommand, ReplyCommand, ReplySender};

const UNSENT_AFTER_RATE_LIMIT: &str = "iris_reply_unsent_after_rate_limit";

fn reply() -> TextReply {
    TextReply::plain(&ReplyCommand {
        room_id: "100".to_owned(),
        message: "hello".to_owned(),
        client_request_id: BASE_ID.to_owned(),
        ..ReplyCommand::default()
    })
}

fn refused(status: u16, retry_after: Option<Duration>) -> TransportError {
    let response =
        HttpError::new(status, "https://iris.test/reply", "").with_retry_after(retry_after);
    TransportError::from(iris_client::Error::http(response))
}

fn epoch_lookup_refused() -> TransportError {
    let response = HttpError::new(429, "https://iris.test/auth/epoch", "");
    TransportError::from(iris_client::Error::from_kind(ErrorKind::NotSent {
        message: "discover authentication epoch".to_owned(),
        cause: Some(Box::new(iris_client::Error::http(response))),
    }))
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
async fn rate_limited_admission_is_resent_with_the_same_request_id() {
    let sender = Sender::new(FakeTransport::with(
        [
            Err(refused(429, Some(Duration::from_secs(2)))),
            Ok(accepted("handoff_completed", "req-1")),
        ],
        [],
    ));
    let started = Instant::now();
    let sent = sender.send_text(&reply(), None).await;
    assert_eq!(sent.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID, BASE_ID]);
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn persistent_rate_limiting_ends_as_unknown_after_seven_sends_with_one_request_id() {
    let sender = Sender::new(FakeTransport::with(
        (0..10).map(|_| Err(refused(429, None))),
        [],
    ));
    let started = Instant::now();
    let error = sender
        .send_text(&reply(), None)
        .await
        .expect_err("exhausted");
    assert!(matches!(error, DeliveryError::Admission(_)));
    assert_eq!(Unconfirmed::from(&error), Unconfirmed::Unknown);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID; 7]);
    assert_eq!(started.elapsed(), Duration::from_millis(11_200));
}

fn admitted_on_the_last_send(
    statuses: impl IntoIterator<Item = Result<ReplyStatusSnapshot, TransportError>>,
) -> Sender<FakeTransport> {
    let sends = (0..6)
        .map(|_| Err(refused(429, None)))
        .chain([Ok(accepted("queued", "req-1"))]);
    Sender::new(FakeTransport::with(sends, statuses))
}

#[tokio::test(start_paused = true)]
async fn a_reply_admitted_on_the_last_send_still_retries_its_status() {
    let sender = admitted_on_the_last_send([
        Err(retryable(Duration::ZERO)),
        Ok(status("req-1", "handoff_completed")),
    ]);
    let started = Instant::now();
    let sent = sender.send_text(&reply(), None).await;
    assert_eq!(sent.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID; 7]);
    assert_eq!(sender.transport().polled(), 2);
    assert_eq!(started.elapsed(), Duration::from_millis(11_400));
}

#[tokio::test(start_paused = true)]
async fn status_retries_after_a_late_admission_stop_at_the_budget_or_the_window() {
    let budget = (0, Duration::ZERO, 7, Duration::from_millis(11_200));
    let window = (48, Duration::from_secs(5), 51, Duration::from_secs(31));
    for (pending, retry_after, polled, confirming) in [budget, window] {
        let statuses = (0..pending)
            .map(|_| Ok(status("req-1", "sending")))
            .chain([Err(retryable(retry_after))]);
        let sender = admitted_on_the_last_send(statuses);
        let started = Instant::now();
        let error = sender
            .send_text(&reply(), None)
            .await
            .expect_err("unconfirmed");
        assert!(matches!(error, DeliveryError::Status(_)));
        assert_eq!(Unconfirmed::from(&error), Unconfirmed::Unknown);
        assert_eq!(sender.transport().sent_ids(), [BASE_ID; 7]);
        assert_eq!(sender.transport().polled(), polled);
        assert_eq!(
            started.elapsed(),
            Duration::from_millis(11_200) + confirming
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_rate_limited_reply_stays_unknown_when_a_later_send_proves_non_delivery() {
    let limited = || Err(refused(429, None));
    let then_unsent = |mut sends: Vec<_>| {
        sends.extend((0..7).map(|_| Err(not_sent())));
        sends
    };
    let mut declined = accepted("queued", "req-1");
    declined.success = false;
    let cases = [
        (then_unsent(vec![limited()]), 7, "admission"),
        (
            then_unsent(vec![Err(not_sent()), limited()]),
            7,
            "admission",
        ),
        (
            then_unsent(vec![limited(), Err(epoch_lookup_refused())]),
            7,
            "admission",
        ),
        (
            vec![limited(), Ok(accepted("failed", "req-1"))],
            2,
            "failed",
        ),
        (vec![limited(), Ok(declined)], 2, "not_accepted"),
    ];
    for (sends, sent, cause) in cases {
        let (logs, _guard) = Logs::capture();
        let sender = Sender::new(FakeTransport::with(sends, []));
        let error = sender.send_text(&reply(), None).await.expect_err(cause);
        assert_eq!(Unconfirmed::from(&error), Unconfirmed::Unknown, "{cause}");
        assert_eq!(sender.transport().sent_ids(), vec![BASE_ID; sent]);
        assert_eq!(logs.count(UNSENT_AFTER_RATE_LIMIT), 1);
        assert_eq!(
            logs.field(UNSENT_AFTER_RATE_LIMIT, "reply_ref"),
            log_ref(BASE_ID)
        );
        assert_eq!(logs.field(UNSENT_AFTER_RATE_LIMIT, "failure_class"), cause);
        assert_eq!(
            logs.field(UNSENT_AFTER_RATE_LIMIT, "delivery_outcome"),
            "unknown"
        );
        logs.assert_absent(&["connect refused", "req-1"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_rate_limited_epoch_lookup_alone_ends_as_not_sent() {
    let (logs, _guard) = Logs::capture();
    let sender = Sender::new(FakeTransport::with(
        (0..10).map(|_| Err(epoch_lookup_refused())),
        [],
    ));
    let error = sender
        .send_text(&reply(), None)
        .await
        .expect_err("exhausted");
    assert_eq!(Unconfirmed::from(&error), Unconfirmed::NotSent);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID; 7]);
    assert_eq!(logs.count(UNSENT_AFTER_RATE_LIMIT), 0);
}

#[tokio::test(start_paused = true)]
async fn a_permanent_failure_after_rate_limiting_stays_permanent() {
    let mut not_joined = status("req-1", "failed");
    not_joined.reason = Some(REPLY_FAILURE_REASON_ROOM_NOT_JOINED.to_owned());
    let cases = [
        (Err(permanent()), "send iris reply"),
        (
            Ok(accepted("queued", "req-1")),
            "bot account is not in the room",
        ),
    ];
    for (second, cause) in cases {
        let (logs, _guard) = Logs::capture();
        let sender = Sender::new(FakeTransport::with(
            [Err(refused(429, None)), second],
            [Ok(not_joined.clone())],
        ));
        let error = sender.send_text(&reply(), None).await.expect_err(cause);
        assert_eq!(Unconfirmed::from(&error), Unconfirmed::Permanent, "{cause}");
        assert!(error.to_string().contains(cause), "{error}");
        assert_eq!(sender.transport().sent_ids(), [BASE_ID; 2]);
        assert_eq!(logs.count(UNSENT_AFTER_RATE_LIMIT), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_rate_limited_image_stays_unknown_when_its_next_handoff_is_denied() {
    struct FirstOnly(AtomicBool);
    impl HandoffGuard for FirstOnly {
        fn permits(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(ready(!self.0.swap(true, Ordering::Relaxed)))
        }
    }
    let sender = Sender::new(FakeTransport::with([Err(refused(429, None))], []));
    let guard = FirstOnly(AtomicBool::new(false));
    let result = sender
        .send_guarded_image(Handoff {
            command: ImageReplyCommand {
                room_id: "100".to_owned(),
                image_data: b"png".to_vec().into(),
                mime_type: "image/png".to_owned(),
                client_request_id: BASE_ID.to_owned(),
                ..ImageReplyCommand::default()
            },
            guard: Some(&guard),
        })
        .await;
    let error = result
        .expect("the refused handoff stays visible")
        .expect_err("not delivered");
    assert_eq!(Unconfirmed::from(&error), Unconfirmed::Unknown);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID]);
}

#[tokio::test(start_paused = true)]
async fn a_server_error_on_admission_stays_unknown_after_one_send() {
    let sender = Sender::new(FakeTransport::with(
        [
            Err(refused(503, None)),
            Ok(accepted("handoff_completed", "req-1")),
        ],
        [],
    ));
    let error = sender.send_text(&reply(), None).await.expect_err("unknown");
    assert_eq!(Unconfirmed::from(&error), Unconfirmed::Unknown);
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
