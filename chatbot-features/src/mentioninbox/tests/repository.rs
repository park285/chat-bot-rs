use super::{Fixture, ROOM, at, digest, message, policy, row};
use crate::mentioninbox::error::{Invalid, Permanent};
use crate::mentioninbox::{
    ClaimState, Digest, Error, MAX_DELIVERY_ATTEMPTS, MAX_MARKDOWN_CHARS, Resolution, SendFailure,
    claim_id, markdown_sha256,
};

async fn claimed(targets: usize) -> (Fixture, String) {
    let fixture = Fixture::open(&policy()).await;
    for index in 0..targets {
        let source = format!("{}", 1_000 + index);
        fixture.admit(&message("10", &source, &["20"]), at(0)).await;
    }
    fixture.admit(&message("20", "2000", &[]), at(3_600)).await;
    fixture.metrics.take();
    (fixture, claim_id(ROOM, "20", "2000"))
}

#[tokio::test]
async fn prepare_validates_and_is_idempotent() {
    let (fixture, id) = claimed(1).await;
    let repository = &fixture.repository;
    let too_long = "가".repeat(MAX_MARKDOWN_CHARS + 1);
    let mismatched = Digest {
        body_sha256: markdown_sha256("other"),
        ..digest("body")
    };
    for (invalid, reason) in [
        (digest(" \n "), Invalid::EmptyBody),
        (digest(&too_long), Invalid::BodyTooLong),
        (mismatched, Invalid::BodyHashMismatch),
    ] {
        let error = repository
            .prepare_claim(&id, invalid)
            .await
            .expect_err("invalid");
        assert!(matches!(error, Error::Invalid(found) if found == reason));
    }
    assert!(matches!(
        repository.prepare_claim("missing", digest("body")).await,
        Err(Error::ClaimNotFound)
    ));
    let prepared = repository
        .prepare_claim(&id, digest("  body  "))
        .await
        .expect("prepare");
    assert_eq!(
        (
            prepared.state,
            prepared.markdown_body.as_str(),
            prepared.rich_text
        ),
        (ClaimState::Ready, "body", true)
    );
    assert_eq!(prepared.body_sha256, markdown_sha256("body"));
    let again = repository
        .prepare_claim(&id, digest("different"))
        .await
        .expect("reload");
    assert_eq!(again.markdown_body, "body");
    fixture.close().await;
}

#[tokio::test]
async fn delivery_start_is_recorded_only_for_ready_claims() {
    let (fixture, id) = claimed(1).await;
    let start = |at| fixture.repository.record_delivery_start(&id, at);
    assert!(!start(at(3_900)).await.expect("preparing"));
    fixture.prepare(&id).await;
    assert!(start(at(3_900)).await.expect("ready"));
    fixture.close().await;
}

#[tokio::test]
async fn repeated_delivery_starts_keep_the_first_attempt_time() {
    let (fixture, id) = claimed(1).await;
    fixture.prepare(&id).await;
    for started_at in [at(3_900), at(7_500)] {
        let recorded = fixture.repository.record_delivery_start(&id, started_at);
        assert!(recorded.await.expect("start"));
    }
    let claim = fixture.active_claim("20").await;
    assert_eq!(
        (
            claim.first_attempt_at,
            claim.last_attempt_at,
            claim.attempts
        ),
        (Some(at(3_900)), None, 0)
    );
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_send_failures_apply_each_attempt_once() {
    let (fixture, id) = claimed(1).await;
    fixture.prepare(&id).await;
    let carriers = 2 * MAX_DELIVERY_ATTEMPTS.unsigned_abs();
    let mut tasks = tokio::task::JoinSet::new();
    for offset in 0..carriers {
        let (repository, id) = (fixture.repository.clone(), id.clone());
        tasks.spawn(async move {
            repository
                .record_send_failure(&id, at(4_000 + offset))
                .await
        });
    }
    let mut attempts = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        let recorded = joined.expect("join").expect("record");
        attempts.extend(recorded.map(|failure| (failure.attempts, failure.state)));
    }
    attempts.sort_unstable_by_key(|attempt| attempt.0);
    let expected: Vec<_> = (1..=MAX_DELIVERY_ATTEMPTS)
        .map(|attempt| {
            let terminal = attempt == MAX_DELIVERY_ATTEMPTS;
            (
                attempt,
                if terminal {
                    ClaimState::Failed
                } else {
                    ClaimState::Ready
                },
            )
        })
        .collect();
    assert_eq!(attempts, expected);
    let stored = Some(("failed".to_owned(), MAX_DELIVERY_ATTEMPTS, 0));
    assert_eq!(fixture.claim_state(&id).await, stored);
    let resolves = fixture.metrics.take().resolves;
    assert_eq!(resolves, [(Resolution::PermanentFailure, 1)]);
    assert!(
        fixture
            .repository
            .load_active_claim(ROOM, "20")
            .await
            .expect("load")
            .is_none()
    );
    fixture.close().await;
}

#[tokio::test]
async fn completion_requires_a_ready_claim_and_is_idempotent() {
    let (fixture, id) = claimed(2).await;
    let complete = |at| fixture.repository.complete_claim(&id, at);
    assert!(matches!(
        complete(at(4_000)).await,
        Err(Error::ClaimNotReady)
    ));
    fixture.prepare(&id).await;
    complete(at(4_000)).await.expect("complete");
    complete(at(4_001)).await.expect("idempotent");
    let delivered = Some(("delivered".to_owned(), 0, 0));
    assert_eq!(fixture.claim_state(&id).await, delivered);
    let mut item = row("20", "delivered", "delivered");
    item.3 = Some(id.clone());
    assert_eq!(fixture.items().await, [item.clone(), item]);
    let resolves = fixture.metrics.take().resolves;
    assert_eq!(resolves, [(Resolution::Delivered, 2)]);
    let active = fixture.repository.load_active_claim(ROOM, "20").await;
    assert!(active.expect("load").is_none());
    fixture.close().await;
}

#[tokio::test]
async fn send_failures_exhaust_into_a_permanent_failure() {
    let (fixture, id) = claimed(1).await;
    let record = |offset: u64| {
        fixture
            .repository
            .record_send_failure(&id, at(4_000 + offset))
    };
    assert_eq!(record(0).await.expect("preparing"), None);
    fixture.prepare(&id).await;
    let mut failures = Vec::new();
    for offset in 0..4 {
        failures.push(record(offset).await.expect("record"));
    }
    let failure = |attempts, state| Some(SendFailure { attempts, state });
    let expected = [
        failure(1, ClaimState::Ready),
        failure(2, ClaimState::Ready),
        failure(3, ClaimState::Failed),
        None,
    ];
    assert_eq!(failures, expected);
    let ignored = row("20", "ignored", "permanent_failure");
    assert_eq!(fixture.items().await, [ignored]);
    let resolves = fixture.metrics.take().resolves;
    assert_eq!(resolves, [(Resolution::PermanentFailure, 1)]);
    fixture.close().await;
}

#[tokio::test]
async fn failing_a_claim_releases_its_items_once() {
    let (fixture, id) = claimed(2).await;
    fixture
        .repository
        .fail_claim(&id, at(4_000))
        .await
        .expect("fail");
    fixture
        .repository
        .fail_claim(&id, at(4_001))
        .await
        .expect("idempotent");
    assert!(matches!(
        fixture.repository.complete_claim(&id, at(4_002)).await,
        Err(Error::ClaimNotReady)
    ));
    assert_eq!(
        fixture.claim_state(&id).await.map(|claim| claim.0),
        Some("failed".to_owned())
    );
    assert_eq!(
        fixture.metrics.take().resolves,
        [(Resolution::PermanentFailure, 2)]
    );
    fixture.close().await;
}

#[tokio::test]
async fn tampered_rows_are_permanent_failures() {
    let (fixture, id) = claimed(1).await;
    fixture
        .repository
        .prepare_claim(&id, digest("body"))
        .await
        .expect("prepare");
    fixture
        .state
        .exec(
            "UPDATE mention_digest_claims SET body_sha256 = printf('%.64d', 0) WHERE id = ?1",
            vec![chatbot_state::testsupport::text(&id)],
        )
        .await
        .expect("tamper");
    let reload = fixture.repository.prepare_claim(&id, digest("body")).await;
    assert!(matches!(
        reload,
        Err(Error::Permanent(Permanent::StoredBodyIntegrity))
    ));
    assert!(reload.expect_err("tampered").is_permanent());
    fixture
        .state
        .exec(
            "UPDATE mention_inbox_items SET state = 'delivered', resolution_reason = 'delivered', \
             consumed_at = updated_at WHERE claim_id = ?1",
            vec![chatbot_state::testsupport::text(&id)],
        )
        .await
        .expect("tamper items");
    assert!(matches!(
        fixture.repository.complete_claim(&id, at(4_000)).await,
        Err(Error::Permanent(Permanent::ClaimedItemChanged))
    ));
    fixture.close().await;
}

#[tokio::test]
async fn blank_claim_ids_are_not_found() {
    let fixture = Fixture::open(&policy()).await;
    assert!(matches!(
        fixture.repository.list_claim_items(" ").await,
        Err(Error::ClaimNotFound)
    ));
    assert!(matches!(
        fixture.repository.complete_claim("", at(0)).await,
        Err(Error::ClaimNotFound)
    ));
    fixture.close().await;
}
