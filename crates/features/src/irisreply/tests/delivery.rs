use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::answermetrics::DeliveryPhase;
use chatbot_platform::digest::log_ref;
use chatbot_state::testsupport::logs::Logs;
use iris_client::{
    REPLY_FAILURE_REASON_ROOM_NOT_JOINED, ReplyConflict, reissued_client_request_id,
};
use tokio::time::Instant;

use super::{BASE_ID, FakeTransport, Phases, accepted, conflict, retryable, status};
use crate::irisreply::{
    DeliveryError, DeliveryOutcome, QUESTION_REPLY, ReplyKind, Sender, TextReply,
};
use crate::types::{FileReplyCommand, ReplyCommand};

fn reply() -> TextReply {
    TextReply::plain(&ReplyCommand {
        room_id: "100".to_owned(),
        message: "hello".to_owned(),
        client_request_id: format!(" {BASE_ID} "),
        thread_id: "200".to_owned(),
        mention: None,
    })
}

async fn send(
    transport: FakeTransport,
) -> (
    Result<DeliveryOutcome, DeliveryError>,
    Sender<FakeTransport>,
) {
    let sender = Sender::new(transport);
    let result = sender.send_text(&reply(), None).await;
    (result, sender)
}

#[tokio::test(start_paused = true)]
async fn fresh_admission_requires_a_handoff_check() {
    let (result, sender) = send(FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "handoff_completed"))],
    ))
    .await;
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Fresh);
    let sent = sender.transport().sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].room.as_str(), sent[0].kind, sent[0].body.as_str()),
        ("100", "message", "hello")
    );
    assert_eq!(sent[0].meta.client_request_id.as_deref(), Some(BASE_ID));
    assert_eq!(sent[0].meta.thread_id.as_deref(), Some("200"));
    assert_eq!(sender.transport().script().polled, ["req-1"]);
}

#[tokio::test(start_paused = true)]
async fn duplicate_admission_reports_duplicate() {
    let mut duplicate = accepted("queued", "req-1");
    duplicate.duplicate = Some(true);
    let (result, sender) = send(FakeTransport::with(
        [Ok(duplicate)],
        [Ok(status("req-1", "handoff_completed"))],
    ))
    .await;
    assert_eq!(sender.transport().script().polled, ["req-1"]);
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Duplicate);
}

#[tokio::test(start_paused = true)]
async fn pending_admission_polls_until_handoff_and_records_phases() {
    let phases = Arc::new(Phases::default());
    let transport = FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [
            Ok(status("req-1", "preparing")),
            Ok(status("req-1", "prepared")),
            Ok(status("req-1", "handoff_completed")),
        ],
    );
    let sender = Sender::new(transport);
    let tracker = phases.tracker();
    let started = Instant::now();
    let result = sender.send_text(&reply(), Some(&tracker)).await;
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(started.elapsed(), Duration::from_millis(200));
    assert_eq!(sender.transport().polled(), 3);
    tracker.finish();
    let observed: Vec<_> = phases
        .observed()
        .into_iter()
        .filter_map(|(phase, _)| phase)
        .collect();
    assert_eq!(
        observed,
        [
            DeliveryPhase::IrisAdmission,
            DeliveryPhase::IrisConfirmation
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn retryable_status_failure_repolls_without_resending() {
    let (logs, _guard) = Logs::capture();
    let transport = FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [
            Err(retryable(Duration::ZERO)),
            Ok(status("req-1", "handoff_completed")),
        ],
    );
    let (result, sender) = QUESTION_REPLY.scope((), send(transport)).await;
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(sender.transport().sent().len(), 1);
    assert_eq!(sender.transport().polled(), 2);
    for event in ["iris_reply_admitted", "iris_reply_confirmation_retry"] {
        assert_eq!(logs.count(event), 1);
        assert_eq!(logs.field(event, "reply_ref"), log_ref(BASE_ID));
    }
    logs.assert_absent(&[BASE_ID, "req-1", "hello"]);
}

#[tokio::test(start_paused = true)]
async fn pre_handoff_conflict_reissues_with_derived_identity() {
    let transport = FakeTransport::with(
        [
            Err(conflict(ReplyConflict::FailedBeforeHandoff)),
            Ok(accepted("queued", "req-2")),
        ],
        [Ok(status("req-2", "handoff_completed"))],
    );
    let (result, sender) = send(transport).await;
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(
        sender.transport().sent_ids(),
        [
            BASE_ID.to_owned(),
            reissued_client_request_id(BASE_ID, 1).expect("derived")
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn exhausted_pre_handoff_reissues_remain_distinct_from_unconfirmed_conflicts() {
    let exhausted = FakeTransport::with(
        (0..3).map(|_| Err(conflict(ReplyConflict::FailedBeforeHandoff))),
        [],
    );
    let (result, sender) = send(exhausted).await;
    let exhausted = result.expect_err("all three attempts rejected");
    assert_matches!(exhausted, DeliveryError::ReissueExhausted(_));
    assert_eq!(
        crate::irisreply::Unconfirmed::from(&exhausted),
        crate::irisreply::Unconfirmed::Permanent
    );
    assert_eq!(sender.transport().sent().len(), 3);
    for code in [ReplyConflict::PayloadMismatch, ReplyConflict::AlreadyExists] {
        let (result, sender) = send(FakeTransport::with([Err(conflict(code))], [])).await;
        assert_eq!(result.expect("settled"), DeliveryOutcome::Conflict);
        assert_eq!(sender.transport().sent().len(), 1);
    }
    assert!(!DeliveryOutcome::Conflict.is_confirmed());
}

#[tokio::test(start_paused = true)]
async fn unknown_conflict_preserves_ambiguous_delivery_for_review() {
    let transport = FakeTransport::with([Err(conflict(ReplyConflict::OutcomeUnknown))], []);
    let (result, sender) = send(transport).await;
    let error = result.expect_err("not a permanent conflict");
    assert_matches!(error, DeliveryError::OutcomeUnknown { .. });
    assert_eq!(
        error.to_string(),
        "iris message delivery outcome_unknown: state=outcome_unknown detail=OutcomeUnknown"
    );
    assert_eq!(error.phase(), DeliveryPhase::IrisAdmission);
    assert_eq!(
        crate::irisreply::Unconfirmed::from(&error),
        crate::irisreply::Unconfirmed::Unknown
    );
    assert!(!error.is_permanent());
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_lost_admission_preserves_room_failure_and_never_reissues_unknown_conflicts() {
    for (code, permanent) in [
        (ReplyConflict::RoomNotJoined, true),
        (ReplyConflict::Unknown, false),
    ] {
        let (result, sender) = send(FakeTransport::with([Err(conflict(code))], [])).await;
        let error = result.expect_err("rejected");
        assert_eq!(error.phase(), DeliveryPhase::IrisAdmission);
        assert_eq!(error.is_permanent(), permanent);
        assert_eq!(
            error.failure_class(),
            if permanent {
                "room_not_joined"
            } else {
                "outcome_unknown"
            }
        );
        assert_eq!(sender.transport().sent_ids(), [BASE_ID]);
        assert_eq!(sender.transport().polled(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn terminal_statuses_fail_without_retry() {
    let mut not_joined = status("req-1", "failed");
    not_joined.reason = Some(REPLY_FAILURE_REASON_ROOM_NOT_JOINED.to_owned());
    let mut failed = status("req-1", "failed");
    failed.detail = Some(" device offline ".to_owned());
    let cases = [
        (
            not_joined,
            "iris message delivery failed: bot account is not in the room",
            "permanent",
        ),
        (
            failed,
            "iris message delivery failed: state=failed detail=device offline",
            "not_sent",
        ),
        (
            status("req-1", "mystery"),
            "iris message delivery outcome_unknown: state=mystery detail=",
            "unknown",
        ),
    ];
    for (snapshot, expected, outcome) in cases {
        let transport = FakeTransport::with([Ok(accepted("queued", "req-1"))], [Ok(snapshot)]);
        let (result, sender) = send(transport).await;
        let error = result.expect_err("terminal");
        assert_eq!(error.to_string(), expected);
        assert_eq!(error.phase(), DeliveryPhase::IrisConfirmation);
        assert_eq!(
            crate::irisreply::Unconfirmed::from(&error).into_str(),
            outcome
        );
        assert_eq!(
            (sender.transport().sent().len(), sender.transport().polled()),
            (1, 1)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn room_not_joined_is_permanent() {
    let mut not_joined = status("req-1", "failed");
    not_joined.reason = Some(REPLY_FAILURE_REASON_ROOM_NOT_JOINED.to_owned());
    let transport = FakeTransport::with([Ok(accepted("queued", "req-1"))], [Ok(not_joined)]);
    let (result, _) = send(transport).await;
    let error = result.expect_err("not joined");
    assert_matches!(
        error,
        DeliveryError::RoomNotJoined {
            kind: ReplyKind::Message,
            phase: DeliveryPhase::IrisConfirmation
        },
    );
    assert!(error.is_permanent());
}

#[tokio::test(start_paused = true)]
async fn confirmation_is_bounded_by_the_poll_timeout() {
    let transport = FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "sending"))],
    );
    let started = Instant::now();
    let (result, sender) = send(transport).await;
    assert_matches!(
        result.expect_err("timed out"),
        DeliveryError::StatusTimeout(ReplyKind::Message),
    );
    assert_eq!(started.elapsed(), Duration::from_secs(35));
    assert!(
        sender.transport().polled() <= 64,
        "{}",
        sender.transport().polled()
    );
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn handoff_completed_after_twenty_seconds_is_confirmed() {
    let statuses = (0..48)
        .map(|_| Ok(status("req-1", "sending")))
        .chain([Ok(status("req-1", "handoff_completed"))]);
    let transport = FakeTransport::with([Ok(accepted("queued", "req-1"))], statuses);
    let started = Instant::now();
    let (result, sender) = send(transport).await;
    assert_eq!(result.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(started.elapsed(), Duration::from_secs(21));
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn retryable_status_failures_share_one_confirmation_deadline() {
    let statuses = (0..6)
        .map(|_| Err(retryable(Duration::ZERO)))
        .chain([Ok(status("req-1", "sending"))]);
    let transport = FakeTransport::with([Ok(accepted("queued", "req-1"))], statuses);
    let started = Instant::now();
    let (result, sender) = send(transport).await;
    assert_matches!(
        result.expect_err("timed out"),
        DeliveryError::StatusTimeout(ReplyKind::Message),
    );
    assert_eq!(started.elapsed(), Duration::from_secs(35));
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn status_retry_backoff_does_not_outlive_the_confirmation_deadline() {
    let statuses = (0..61)
        .map(|_| Ok(status("req-1", "sending")))
        .chain([Err(retryable(Duration::from_secs(5)))]);
    let transport = FakeTransport::with([Ok(accepted("queued", "req-1"))], statuses);
    let started = Instant::now();
    let (result, sender) = send(transport).await;
    let error = result.expect_err("unconfirmed");
    assert_matches!(error, DeliveryError::Status(_));
    assert_eq!(
        crate::irisreply::Unconfirmed::from(&error),
        crate::irisreply::Unconfirmed::Unknown
    );
    assert!(started.elapsed() <= Duration::from_secs(35));
    assert_eq!(sender.transport().polled(), 62);
    assert_eq!(sender.transport().sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn malformed_admissions_do_not_poll_or_authorize_a_new_send() {
    let mut refused = accepted("queued", "req-1");
    refused.success = false;
    for response in [
        refused,
        accepted("queued", " "),
        accepted("failed", "req-1"),
        accepted("handoff_completed", "req-1"),
    ] {
        let (result, sender) = send(FakeTransport::with([Ok(response)], [])).await;
        let error = result.expect_err("invalid receipt");
        assert_eq!(
            crate::irisreply::Unconfirmed::from(&error),
            crate::irisreply::Unconfirmed::Unknown
        );
        assert_eq!(error.phase(), DeliveryPhase::IrisAdmission);
        assert_eq!(
            (sender.transport().sent().len(), sender.transport().polled()),
            (1, 0)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn missing_client_request_id_never_sends() {
    let sender = Sender::new(FakeTransport::default());
    let blank = TextReply::plain(&ReplyCommand {
        room_id: "100".to_owned(),
        message: "hello".to_owned(),
        client_request_id: "  ".to_owned(),
        ..ReplyCommand::default()
    });
    let error = sender
        .send_text(&blank, None)
        .await
        .expect_err("missing id");
    assert_matches!(error, DeliveryError::MissingClientRequestId);
    let file = sender
        .send_file(FileReplyCommand::default(), None)
        .await
        .expect_err("missing id");
    assert_matches!(file, DeliveryError::MissingClientRequestId);
    assert_eq!(sender.transport().sent().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn file_reply_validates_thread_and_settles_conflicts() {
    let transport = FakeTransport::with(
        [
            Ok(accepted("queued", "req-1")),
            Err(conflict(ReplyConflict::PayloadMismatch)),
        ],
        [Ok(status("req-1", "handoff_completed"))],
    );
    let sender = Sender::new(transport);
    let command = FileReplyCommand {
        room_id: "100".to_owned(),
        file_name: "a.txt".to_owned(),
        content_type: "text/plain".to_owned(),
        data: b"body".to_vec(),
        client_request_id: "chatbotrs:file:0001".to_owned(),
        thread_id: "12a".to_owned(),
    };
    let first = sender.send_file(command.clone(), None).await;
    let second = sender.send_file(command, None).await;
    assert_eq!(first.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(second.expect("settled"), DeliveryOutcome::Conflict);
    let sent = sender.transport().sent();
    assert_eq!(sent[0].kind, "file");
    assert_eq!(sent[0].meta.thread_id, None);
}

#[tokio::test(start_paused = true)]
async fn cancelled_delivery_stops_and_resends_with_the_same_identity() {
    let sender = Sender::new(FakeTransport::with(
        [Err(super::not_sent()), Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "handoff_completed"))],
    ));
    let cancelled =
        tokio::time::timeout(Duration::from_millis(100), sender.send_text(&reply(), None)).await;
    assert!(cancelled.is_err());
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(sender.transport().sent().len(), 1);
    let resent = sender.send_text(&reply(), None).await;
    assert_eq!(resent.expect("delivered"), DeliveryOutcome::Fresh);
    assert_eq!(sender.transport().sent_ids(), [BASE_ID, BASE_ID]);
}

#[tokio::test(start_paused = true)]
async fn cancelled_confirmation_still_reports_elapsed_phases() {
    let phases = Arc::new(Phases::default());
    let sender = Sender::new(FakeTransport::with(
        [Ok(accepted("queued", "req-1"))],
        [Ok(status("req-1", "sending"))],
    ));
    let tracker = phases.tracker();
    let cancelled = tokio::time::timeout(
        Duration::from_millis(250),
        sender.send_text(&reply(), Some(&tracker)),
    )
    .await;
    assert!(cancelled.is_err());
    drop(tracker);
    let confirmation = phases
        .observed()
        .into_iter()
        .find(|(phase, _)| *phase == Some(DeliveryPhase::IrisConfirmation));
    assert_eq!(
        confirmation,
        Some((
            Some(DeliveryPhase::IrisConfirmation),
            Duration::from_millis(250)
        ))
    );
}
