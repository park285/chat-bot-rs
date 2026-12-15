use std::collections::HashSet;
use std::time::Duration;

use super::super::{Controller, Disposition};
use super::{
    Fixture, Names, RETURN_LOG, ROOM, TARGET, Visible, conflict, permanent, retryable, returning,
};
use crate::bot::irisreply::Sender;
use crate::bot::mentioninbox::{
    AccessPolicy, ClaimState, Digest, MAX_DELIVERY_ATTEMPTS, PolicyPhase, PolicyScope, SendResult,
    client_request_id,
};
use crate::bot::types::MessageContext;

fn open_chat() -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        user_id: TARGET.to_owned(),
        room_type: "OM".to_owned(),
        ..MessageContext::default()
    }
}

#[tokio::test]
async fn prepares_and_delivers_the_digest_once() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    fixture.assert_delivered_once(&claim).await;
    let visible = fixture.iris.visible();
    assert_eq!(visible[0].thread_id.as_deref(), Some(RETURN_LOG));
    assert!(!visible[0].rich_text);
    assert!(visible[0].body.contains("놓친 멘션 1건"));
    let row = fixture.claim_row(&claim).await.expect("claim");
    assert_eq!((row.attempts, row.started), (0, true));
    assert_eq!(fixture.metrics.sends(), [SendResult::Success]);
    assert_eq!(fixture.metrics.items(), [1]);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_eq!(fixture.iris.visible().len(), 1);
    assert_eq!(fixture.iris.attempts().len(), 1);
    fixture.close().await;
}

#[tokio::test]
async fn open_chat_sends_the_stored_markdown_as_rich_text() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let controller = fixture.controller(None);
    let meta = open_chat();
    assert_eq!(
        controller.handle_return(&returning(), Some(&meta)).await,
        Disposition::Continue
    );
    let row = fixture.claim_row(&claim).await.expect("claim");
    let visible = fixture.iris.visible();
    assert!(visible[0].rich_text);
    assert_eq!(Some(visible[0].body.clone()), row.body);
    fixture.close().await;
}

#[tokio::test]
async fn sender_names_come_from_one_deduplicated_lookup() {
    let fixture = Fixture::open().await;
    fixture.claim_with(&["10", "11", "10"]).await;
    let names = Names::with(&[("10", "알파"), ("11", "  "), ("99", "외부인")]);
    let controller = fixture.controller(Some(names));
    controller
        .handle_return(&returning(), Some(&open_chat()))
        .await;
    let body = fixture.iris.visible()[0].body.clone();
    assert!(body.contains("알파"), "{body}");
    assert!(body.contains(r"name\-11"), "{body}");
    assert!(!body.contains("외부인"), "{body}");
    let requests = controller.deps.lookup.as_ref().expect("lookup").requests();
    assert_eq!(requests, [vec!["10".to_owned(), "11".to_owned()]]);
    fixture.close().await;
}

#[tokio::test]
async fn unavailable_lookup_falls_back_to_snapshots() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let names = Names {
        unavailable: true,
        ..Names::with(&[("10", "알파")])
    };
    let controller = fixture.controller(Some(names));
    controller
        .handle_return(&returning(), Some(&open_chat()))
        .await;
    fixture.assert_delivered_once(&claim).await;
    let body = fixture.iris.visible()[0].body.clone();
    assert!(
        body.contains(r"name\-10") && !body.contains("알파"),
        "{body}"
    );
    fixture.close().await;
}

fn gaps(fixture: &Fixture) -> Vec<Duration> {
    fixture
        .iris
        .attempts()
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .collect()
}

#[tokio::test(start_paused = true)]
async fn transient_send_failures_back_off_inside_one_attempt() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.fail_next([retryable(), retryable()]);
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    fixture.assert_delivered_once(&claim).await;
    assert_eq!(
        gaps(&fixture),
        [Duration::from_millis(200), Duration::from_millis(400)]
    );
    assert_eq!(fixture.claim_row(&claim).await.expect("claim").attempts, 0);
    fixture.close().await;
}

#[tokio::test(start_paused = true)]
async fn retryable_failures_stop_at_the_delivery_attempt_limit() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.fail_next((0..64).map(|_| retryable()));
    let controller = fixture.controller(None);
    let mut states = Vec::new();
    for _ in 0..MAX_DELIVERY_ATTEMPTS {
        let disposition = controller.handle_return(&returning(), None).await;
        assert_eq!(disposition, Disposition::Continue);
        let row = fixture.claim_row(&claim).await.expect("claim");
        states.push((row.state, row.attempts));
    }
    assert_eq!(
        states,
        [
            ("ready".to_owned(), 1),
            ("ready".to_owned(), 2),
            ("failed".to_owned(), 3)
        ]
    );
    let backoff = [200, 400, 800, 1_600, 3_200, 5_000].map(Duration::from_millis);
    let per_round = backoff.len() + 1;
    assert_eq!(fixture.iris.attempts().len(), per_round * 3);
    for round in gaps(&fixture).chunks(per_round) {
        assert_eq!(&round[..backoff.len()], backoff);
    }
    let sends = [
        SendResult::Retryable,
        SendResult::Retryable,
        SendResult::Permanent,
    ];
    assert_eq!(fixture.metrics.sends(), sends);
    controller.handle_return(&returning(), None).await;
    assert_eq!(fixture.iris.attempts().len(), per_round * 3);
    assert_eq!(fixture.iris.visible(), Vec::new());
    fixture.close().await;
}

async fn assert_failed_without_delivery(fixture: &Fixture, claim: &str) {
    let row = fixture.claim_row(claim).await.expect("claim");
    assert_eq!(row.state, ClaimState::Failed.as_str());
    let states: HashSet<_> = fixture.item_states().await.into_iter().collect();
    assert!(
        !states.iter().any(|(state, _)| state == "claimed"),
        "{states:?}"
    );
}

#[tokio::test]
async fn permanent_send_failure_fails_the_claim() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.fail_next([permanent()]);
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_failed_without_delivery(&fixture, &claim).await;
    assert_eq!(fixture.iris.attempts().len(), 1);
    assert_eq!(fixture.metrics.sends(), [SendResult::Permanent]);
    fixture.close().await;
}

#[tokio::test]
async fn payload_conflict_fails_the_claim_without_a_second_message() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.seed(Visible {
        request_id: client_request_id(&claim),
        body: "다른 본문".to_owned(),
        rich_text: false,
        thread_id: None,
    });
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_failed_without_delivery(&fixture, &claim).await;
    assert_eq!(fixture.iris.visible().len(), 1);
    assert_eq!(fixture.metrics.sends(), [SendResult::Permanent]);
    fixture.close().await;
}

#[tokio::test]
async fn conflict_transport_error_is_permanent() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture.iris.fail_next([conflict()]);
    let controller = fixture.controller(None);
    controller.handle_return(&returning(), None).await;
    assert_failed_without_delivery(&fixture, &claim).await;
    fixture.close().await;
}

#[tokio::test]
async fn delivery_policy_blocks_are_observed_and_skipped() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let mut deps = fixture.deps(
        fixture.repository(),
        Sender::new(fixture.iris.clone()),
        None::<Names>,
    );
    deps.access = AccessPolicy::new(true, &[] as &[&str], &[TARGET]);
    let blocked = Controller::new(deps);
    assert_eq!(
        blocked.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_eq!(
        fixture.metrics.blocks(),
        [(PolicyPhase::Delivery, PolicyScope::User, 1)]
    );
    let mut deps = fixture.deps(
        fixture.repository(),
        Sender::new(fixture.iris.clone()),
        None::<Names>,
    );
    deps.banned_room_ids.insert(ROOM.to_owned());
    Controller::new(deps)
        .handle_return(&returning(), None)
        .await;
    assert_eq!(fixture.metrics.blocks().len(), 1);
    let row = fixture.claim_row(&claim).await.expect("claim");
    assert_eq!(row.state, "preparing");
    assert_eq!(fixture.iris.attempts(), Vec::new());
    fixture.close().await;
}

#[tokio::test]
async fn retry_window_expiry_fails_the_claim_before_sending() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture
        .exec("UPDATE mention_digest_claims SET created_at = created_at - 145 * 3600 * 1000")
        .await;
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_failed_without_delivery(&fixture, &claim).await;
    assert_eq!(fixture.iris.attempts(), Vec::new());
    assert_eq!(fixture.metrics.sends(), [SendResult::Permanent]);
    fixture.close().await;
}

#[tokio::test]
async fn tampered_ready_body_is_rejected_permanently() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let digest = Digest {
        markdown_body: "본문".to_owned(),
        body_sha256: String::new(),
        rich_text: false,
    };
    fixture
        .repository()
        .prepare_claim(&claim, digest)
        .await
        .expect("prepare");
    let zeros = "0".repeat(64);
    fixture
        .exec(&format!(
            "UPDATE mention_digest_claims SET body_sha256 = '{zeros}'"
        ))
        .await;
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_failed_without_delivery(&fixture, &claim).await;
    assert_eq!(fixture.iris.attempts(), Vec::new());
    fixture.close().await;
}

#[tokio::test]
async fn identity_mismatch_fails_the_claim() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    fixture
        .exec("UPDATE mention_digest_claims SET return_message_id = '2001'")
        .await;
    let controller = fixture.controller(None);
    controller.handle_return(&returning(), None).await;
    assert_failed_without_delivery(&fixture, &claim).await;
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_returns_on_one_controller_deliver_once() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    let controller = fixture.controller(None);
    let message = returning();
    let (first, second) = tokio::join!(
        controller.handle_return(&message, None),
        controller.handle_return(&message, None)
    );
    assert_eq!(
        (first, second),
        (Disposition::Continue, Disposition::Continue)
    );
    fixture.assert_delivered_once(&claim).await;
    assert_eq!(fixture.claim_row(&claim).await.expect("claim").attempts, 0);
    assert_eq!(controller.locks.contenders(&claim), 0);
    fixture.close().await;
}

#[tokio::test]
async fn independent_controllers_racing_never_show_two_messages() {
    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10", "11"]).await;
    let (left, right) = (fixture.controller(None), fixture.controller(None));
    let message = returning();
    let (first, second) = tokio::join!(
        left.handle_return(&message, None),
        right.handle_return(&message, None)
    );
    assert_eq!(
        (first, second),
        (Disposition::Continue, Disposition::Continue)
    );
    fixture.assert_delivered_once(&claim).await;
    fixture.close().await;
}

#[tokio::test]
async fn expired_claim_releases_new_due_mentions_on_the_first_return() {
    use super::{ago, webhook};

    for prune_first in [false, true] {
        let fixture = Fixture::open().await;
        let claim = fixture.claim_with(&["10"]).await;
        expire_claim(&fixture, &claim, prune_first).await;
        fixture
            .admit(
                webhook("11", "89211", &[TARGET]),
                ago(Duration::from_mins(30)),
            )
            .await;
        fixture
            .admit(webhook(TARGET, "89212", &[]), ago(Duration::from_mins(1)))
            .await;
        let controller = fixture.controller(None);
        let mut message = returning();
        message.chat_log_id = "89212".to_owned();
        assert_eq!(
            controller.handle_return(&message, None).await,
            Disposition::Continue
        );
        let items = fixture.item_states().await;
        assert_eq!(
            fixture.claim_row(&claim).await.expect("closed old").state,
            "failed"
        );
        assert_eq!(
            (items[0].0.as_str(), items[1].0.as_str()),
            ("ignored", "delivered")
        );
        assert_eq!(fixture.iris.visible().len(), 1);
        assert_eq!(
            fixture.iris.visible()[0].thread_id.as_deref(),
            Some("89212")
        );
        assert_eq!(
            controller.handle_return(&message, None).await,
            Disposition::Continue
        );
        assert_eq!(fixture.iris.attempts().len(), 1);
        fixture.close().await;
    }
}

#[tokio::test]
async fn admission_and_pruning_skip_a_live_sender_and_respect_first_attempt_time() {
    use super::{ago, webhook};

    let fixture = Fixture::open().await;
    let claim = fixture.claim_with(&["10"]).await;
    let controller = fixture.controller(None);
    let held = controller.locks.lock(&claim).await;
    fixture
        .exec("UPDATE mention_digest_claims SET created_at=created_at-192*3600*1000")
        .await;
    fixture
        .admit(webhook(TARGET, "89212", &[]), ago(Duration::from_mins(1)))
        .await;
    fixture
        .repository()
        .prune(ago(Duration::from_hours(168)), 1)
        .await
        .expect("prune");
    assert_eq!(
        fixture.claim_row(&claim).await.expect("live claim").state,
        "preparing"
    );
    assert_eq!(controller.locks.contenders(&claim), 1);
    drop(held);
    fixture
        .exec("UPDATE mention_digest_claims SET first_attempt_at=updated_at")
        .await;
    fixture
        .admit(webhook(TARGET, "89213", &[]), ago(Duration::from_mins(1)))
        .await;
    fixture
        .repository()
        .prune(ago(Duration::from_hours(168)), 1)
        .await
        .expect("prune");
    assert_eq!(
        fixture
            .claim_row(&claim)
            .await
            .expect("fresh attempt")
            .state,
        "preparing"
    );
    assert_eq!(controller.locks.contenders(&claim), 0);
    fixture.close().await;
}

#[tokio::test]
async fn uncertain_admission_does_not_retry_in_the_same_delivery_attempt() {
    use crate::bot::irisreply::{FailureClass, TransportError};
    let fixture = Fixture::open().await;
    let id = fixture.claim_with(&["10"]).await;
    let uncertain = TransportError::new(
        FailureClass {
            retryable: true,
            ..FailureClass::default()
        },
        "response lost",
    );
    fixture.iris.fail_next([uncertain]);
    let controller = fixture.controller(None);
    assert_eq!(
        controller.handle_return(&returning(), None).await,
        Disposition::Continue
    );
    assert_eq!(fixture.iris.attempts().len(), 1);
    assert_eq!(fixture.claim_row(&id).await.expect("pending").attempts, 1);
    fixture.close().await;
}

async fn expire_claim(fixture: &Fixture, claim: &str, prune_first: bool) {
    use super::ago;
    fixture.exec("UPDATE mention_digest_claims SET created_at=created_at-192*3600*1000, returned_at=returned_at-192*3600*1000, updated_at=updated_at-192*3600*1000").await;
    fixture
        .exec("UPDATE mention_inbox_items SET mentioned_at=mentioned_at-192*3600*1000")
        .await;
    if prune_first {
        fixture
            .repository()
            .prune(ago(Duration::from_hours(168)), 1)
            .await
            .expect("prune");
        assert_eq!(
            fixture.claim_row(claim).await.expect("old claim").state,
            "failed"
        );
    }
}
