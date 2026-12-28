use std::time::Duration;

use tokio::time::Instant;

use super::{FakeTransport, accepted, conflict, status};
use crate::irisreply::{DeliveryError, PollPolicy, ReplyKind, Sender, batch_client_request_id};
use crate::types::ImageReplyCommand;

fn image(id: &str, data: &str) -> ImageReplyCommand {
    ImageReplyCommand {
        room_id: "100".to_owned(),
        image_data: data.as_bytes().to_vec().into(),
        mime_type: " image/png ".to_owned(),
        client_request_id: id.to_owned(),
        thread_id: " 300 ".to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn single_image_sends_mime_and_raw_thread() {
    let sender = Sender::new(FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "handoff_completed"))],
    ));
    sender
        .send_images(&[image("chatbotrs:img:0001", "png")], None)
        .await
        .expect("delivered");
    let sent = sender.transport().sent();
    assert_eq!((sent[0].kind, sent[0].body.as_str()), ("image", "png"));
    assert_eq!(sent[0].image_content_type.as_deref(), Some("image/png"));
    assert_eq!(sent[0].meta.thread_id.as_deref(), Some("300"));
}

#[tokio::test(start_paused = true)]
async fn batch_uses_a_derived_identity_and_no_mime() {
    let sender = Sender::new(FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "handoff_completed"))],
    ));
    let commands = vec![
        image("chatbotrs:img:0001", "a"),
        image("chatbotrs:img:0002", "b"),
    ];
    let expected = batch_client_request_id(&commands).expect("batch request id");
    sender
        .send_images(&commands, None)
        .await
        .expect("delivered");
    let sent = sender.transport().sent();
    assert_eq!(sent[0].images, 2);
    assert_eq!(
        sent[0].meta.client_request_id.as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(sent[0].image_content_type, None);
}

#[tokio::test(start_paused = true)]
async fn batches_must_target_one_room_and_thread() {
    let sender = Sender::new(FakeTransport::default());
    let mut other_room = image("chatbotrs:img:0002", "b");
    other_room.room_id = "101".to_owned();
    let mut other_thread = image("chatbotrs:img:0003", "c");
    other_thread.thread_id = "301".to_owned();
    for stray in [other_room, other_thread] {
        let error = sender
            .send_images(&[image("chatbotrs:img:0001", "a"), stray], None)
            .await
            .expect_err("mixed batch");
        assert!(matches!(error, DeliveryError::MixedImageBatch));
    }
    sender
        .send_images(&[], None)
        .await
        .expect("nothing to send");
    assert_eq!(sender.transport().sent().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn batch_without_complete_identities_is_rejected() {
    let sender = Sender::new(FakeTransport::default());
    let error = sender
        .send_images(&[image("chatbotrs:img:0001", "a"), image(" ", "b")], None)
        .await
        .expect_err("missing id");
    assert!(matches!(error, DeliveryError::MissingClientRequestId));
}

#[tokio::test(start_paused = true)]
async fn missing_image_receipt_stops_after_admission() {
    let sender = Sender::new(FakeTransport::with(
        [Ok(accepted("queued", "")), Ok(accepted("queued", "req-2"))],
        [Ok(status("req-2", "handoff_completed"))],
    ));
    let error = sender
        .send_image(&image("chatbotrs:img:0001", "a"), None)
        .await
        .expect_err("ambiguous handoff");
    assert!(matches!(error, DeliveryError::OutcomeUnknown { .. }));
    assert_eq!(sender.transport().sent().len(), 1);
    assert_eq!(sender.transport().polled(), 0);
}

#[tokio::test(start_paused = true)]
async fn image_admission_requires_a_canonical_receipt() {
    let states = [
        "",
        "sent",
        "delivered",
        "success",
        "accepted",
        "pending",
        " handoff_completed ",
        "HANDOFF_COMPLETED",
        "outcome_unknown",
        "failed",
    ];
    for state in states {
        let sender = Sender::new(FakeTransport::with([Ok(accepted(state, "req"))], []));
        let error = sender
            .send_image(&image("chatbotrs:img:0001", "a"), None)
            .await
            .expect_err(state);
        assert!(!error.is_retryable(), "{state}");
        let calls = (sender.transport().sent().len(), sender.transport().polled());
        assert_eq!(calls, (1, 0), "{state}");
    }
}

#[tokio::test(start_paused = true)]
async fn image_conflicts_remain_errors() {
    let sender = Sender::new(FakeTransport::with(
        [Err(conflict(iris_client::ReplyConflict::PayloadMismatch))],
        [],
    ));
    let error = sender
        .send_image(&image("chatbotrs:img:0001", "a"), None)
        .await
        .expect_err("conflict");
    assert!(matches!(error, DeliveryError::Conflict(_)));
}

#[tokio::test(start_paused = true)]
async fn image_confirmation_uses_the_image_poll_interval() {
    let sender = Sender::new(FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "sending"))],
    ));
    let started = Instant::now();
    let error = sender
        .send_image(&image("chatbotrs:img:0001", "a"), None)
        .await
        .expect_err("timeout");
    assert_eq!(started.elapsed(), Duration::from_secs(35));
    assert!(matches!(
        error,
        DeliveryError::StatusTimeout(ReplyKind::Image)
    ));
    assert!(
        sender.transport().polled() <= 44,
        "{}",
        sender.transport().polled()
    );
}

#[test]
fn poll_policies_keep_their_interval_and_timeout() {
    assert_eq!(
        PollPolicy::TEXT.delay(Duration::ZERO),
        Duration::from_millis(100)
    );
    assert_eq!(
        PollPolicy::TEXT.delay(Duration::from_secs(3)),
        Duration::from_secs(1)
    );
    assert_eq!(PollPolicy::IMAGE.timeout(), Duration::from_secs(35));
}
