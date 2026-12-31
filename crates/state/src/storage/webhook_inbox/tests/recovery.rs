use std::assert_matches;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use chatbot_platform::errorchain::Chain;
use sqlitedb::rusqlite::types::Value;

use super::{Fixture, Row, message_id, now_ms};
use crate::storage::webhook_inbox::{
    CommandEffect, DeadReason, ExpiredClaims, RecoveryResult, Settlement, Transition,
};

const LEASE_EXPIRED: &str = "processing lease expired";
const EXHAUSTED: &str = "processing lease expired; max attempts exhausted";
const STALE: &str = "inbox age exceeded";

async fn expire(fixture: &Fixture, id: &str) {
    fixture
        .exec(
            "UPDATE iris_webhook_inbox SET lease_until = ?1 WHERE message_id = ?2",
            vec![Value::Integer(now_ms() - 1_000), message_id(id)],
        )
        .await;
}

fn expired(max_attempts: i64, limit: usize) -> ExpiredClaims {
    ExpiredClaims {
        now: SystemTime::now(),
        max_attempts,
        limit,
    }
}

async fn recover(fixture: &Fixture, max_attempts: i64, limit: usize) -> RecoveryResult {
    fixture
        .repo
        .recover_expired_claims(expired(max_attempts, limit), None)
        .await
        .expect("recover expired claims")
}

#[tokio::test]
async fn crashed_partition_head_waits_for_lease_recovery() {
    let fixture = Fixture::open().await;
    fixture.admit_in("head", "").await;
    fixture.admit_in("next", "").await;
    fixture.claim_one().await;
    expire(&fixture, "head").await;
    assert_eq!(fixture.claim(10).await.items.len(), 0);
    let retried = RecoveryResult {
        retried: 1,
        ..RecoveryResult::default()
    };
    assert_eq!(recover(&fixture, 5, 10).await, retried);
    assert_eq!(
        fixture.row("head").await,
        Row::pending(1, LEASE_EXPIRED, true)
    );
    let again = fixture.claim_one().await;
    assert_eq!(
        (again.message_id.as_str(), again.attempts),
        ("message:head", 2)
    );
    fixture.close().await;
}

#[tokio::test]
async fn exhausted_expired_claims_are_dead_lettered() {
    let fixture = Fixture::open().await;
    fixture.admit_in("exhausted", "").await;
    fixture.claim_one().await;
    expire(&fixture, "exhausted").await;
    let dead = RecoveryResult {
        dead: 1,
        ..RecoveryResult::default()
    };
    assert_eq!(recover(&fixture, 1, 10).await, dead);
    assert_eq!(
        fixture.row("exhausted").await,
        Row::terminal("manual_review", Some(EXHAUSTED), 1, EXHAUSTED)
    );
    fixture.close().await;
}

#[tokio::test]
async fn live_and_blocked_claims_are_left_alone() {
    let fixture = Fixture::open().await;
    fixture.admit_in("live", "live").await;
    fixture.admit_in("blocked", "blocked").await;
    assert_eq!(fixture.claim(10).await.items.len(), 2);
    expire(&fixture, "blocked").await;
    fixture.draws.block("blocked");
    assert_eq!(
        recover(&fixture, 5, 10).await,
        RecoveryResult {
            blocked: 1,
            ..RecoveryResult::default()
        }
    );
    let statuses = (
        fixture.row("live").await.status,
        fixture.row("blocked").await.status,
    );
    assert_eq!(statuses, ("processing".to_owned(), "processing".to_owned()));
    fixture.close().await;
}

#[tokio::test]
async fn recovery_is_bounded_and_converges() {
    let fixture = Fixture::open().await;
    for id in ["a", "b", "c"] {
        fixture.admit_in(id, id).await;
    }
    assert_eq!(fixture.claim(10).await.items.len(), 3);
    for id in ["a", "b", "c"] {
        expire(&fixture, id).await;
    }
    let retried: Vec<_> = [
        recover(&fixture, 5, 2).await,
        recover(&fixture, 5, 2).await,
        recover(&fixture, 5, 2).await,
    ]
    .iter()
    .map(|result| result.retried)
    .collect();
    assert_eq!(retried, [2, 1, 0]);
    fixture.close().await;
}

#[tokio::test]
async fn draw_evidence_settles_expired_claims() {
    let fixture = Fixture::open().await;
    fixture.admit_in("started", "started").await;
    fixture.admit_in("handed", "handed").await;
    assert_eq!(fixture.claim(10).await.items.len(), 2);
    expire(&fixture, "started").await;
    expire(&fixture, "handed").await;
    fixture.draws.record("started", "provider_started");
    fixture.draws.record("handed", "handoff_completed");
    let settled = RecoveryResult {
        dead: 1,
        unknown: 1,
        completed: 1,
        ..RecoveryResult::default()
    };
    assert_eq!(recover(&fixture, 5, 10).await, settled);
    assert_eq!(
        fixture.row("started").await,
        Row::terminal(
            "manual_review",
            Some("outcome_unknown"),
            1,
            "outcome_unknown"
        )
    );
    assert_eq!(
        fixture.row("handed").await,
        Row::terminal("completed", None, 1, "")
    );
    fixture.close().await;
}

#[tokio::test]
async fn reconciler_failure_rolls_back_recovery() {
    let fixture = Fixture::open().await;
    fixture.admit_in("held", "").await;
    fixture.claim_one().await;
    expire(&fixture, "held").await;
    fixture.draws.unavailable.store(true, Ordering::SeqCst);
    let failed = fixture
        .repo
        .recover_expired_claims(expired(5, 10), None)
        .await
        .expect_err("draw ledger unavailable");
    assert_eq!(
        Chain(&failed).to_string(),
        "reconcile inbox draw evidence: draw ledger unavailable"
    );
    assert_eq!(fixture.row("held").await.status, "processing");
    fixture.close().await;
}

#[tokio::test]
async fn stale_sweep_completes_only_old_pending_rows() {
    let fixture = Fixture::open().await;
    fixture.admit_in("live", "live").await;
    fixture.claim_one().await;
    fixture.admit_in("old", "old").await;
    let swept = fixture
        .repo
        .mark_stale_before(SystemTime::now() + Duration::from_secs(1), 10, None)
        .await
        .expect("mark stale");
    let stale = RecoveryResult {
        stale: 1,
        ..RecoveryResult::default()
    };
    assert_eq!(swept, stale);
    assert_eq!(
        fixture.row("old").await,
        Row::terminal("completed", Some(STALE), 0, STALE)
    );
    assert_eq!(fixture.row("live").await.status, "processing");
    fixture.close().await;
}

#[tokio::test]
async fn emoticon_receipts_preserve_prepared_delivered_unknown_and_permanent_results() {
    let fixture = Fixture::open().await;
    admit_emoticon_receipts(&fixture).await;
    assert_eq!(fixture.claim(10).await.items.len(), 4);
    for id in ["selected", "sent", "uncertain", "rejected"] {
        expire(&fixture, id).await;
    }
    let result = recover(&fixture, 5, 10).await;
    assert_eq!(
        result,
        RecoveryResult {
            retried: 1,
            completed: 1,
            dead: 2,
            unknown: 1,
            permanent: 1,
            blocked: 0,
            stale: 0
        }
    );
    assert_eq!(fixture.row("selected").await.status, "pending");
    assert_eq!(fixture.row("sent").await.status, "completed");
    assert_eq!(
        fixture.row("uncertain").await,
        Row::terminal(
            "manual_review",
            Some("outcome_unknown"),
            1,
            "outcome_unknown"
        )
    );
    assert_eq!(
        fixture.row("rejected").await,
        Row::terminal("manual_review", Some("permanent"), 1, "permanent")
    );
    fixture.close().await;
}

async fn admit_emoticon_receipts(fixture: &Fixture) {
    for (id, state) in [
        ("selected", "prepared"),
        ("sent", "handoff_completed"),
        ("uncertain", "outcome_unknown"),
        ("rejected", "failed"),
    ] {
        fixture.admit_in(id, id).await;
        fixture.exec("INSERT INTO emoticon_command_replies (canonical_message_id, room_id, user_id, pack_name, pack_revision, item_key, content_sha256, client_request_id, content_type, data, state, created_at) VALUES (?1, 'room', 'user', 'packcon', 1, 'key', zeroblob(32), 'client-request', 'image/png', iif(?2 = 'prepared', x'01', x''), ?2, 0)", vec![message_id(id), Value::Text(state.into())]).await;
    }
}

#[tokio::test]
async fn deleting_an_inbox_row_only_releases_its_own_emoticon_receipt() {
    let fixture = Fixture::open().await;
    admit_emoticon_receipts(&fixture).await;
    let remaining = "SELECT count(*) FROM emoticon_command_replies";
    assert_eq!(fixture.count(remaining).await, 4);
    fixture
        .exec(
            "DELETE FROM iris_webhook_inbox WHERE scope = 'chatbotrs' AND message_id = ?1",
            vec![message_id("sent")],
        )
        .await;
    assert_eq!(fixture.count(remaining).await, 3);
    assert_eq!(
        fixture
            .count(
                "SELECT count(*) FROM emoticon_command_replies WHERE state = 'handoff_completed'"
            )
            .await,
        0
    );
    fixture.close().await;
}

fn retry() -> Settlement<'static> {
    Settlement::Retry {
        detail: "failed",
        available_at: SystemTime::now(),
        max_attempts: 4,
        terminal: None,
    }
}

#[tokio::test]
async fn unfinished_generation_stops_both_normal_and_crash_retries() {
    let fixture = Fixture::open().await;
    for id in ["failed", "crash"] {
        fixture.admit_in(id, id).await;
        let item = fixture.claim_one().await;
        let claim = fixture.repo.effect_claim(&item);
        assert!(
            claim
                .begin("message:wrong", CommandEffect::Generation, None)
                .await
                .is_err()
        );
        claim
            .begin(&item.message_id, CommandEffect::Generation, None)
            .await
            .expect("begin");
        assert!(
            claim
                .begin(&item.message_id, CommandEffect::Generation, None)
                .await
                .is_err()
        );
        if id == "failed" {
            assert_eq!(
                fixture.settle(&item, retry()).await,
                Transition::Dead(DeadReason::OutcomeUnknown)
            );
        } else {
            expire(&fixture, id).await;
            assert_eq!(recover(&fixture, 5, 1).await.unknown, 1);
        }
        let row = fixture.row(id).await;
        assert_eq!(
            row,
            Row::terminal(
                "manual_review",
                Some("outcome_unknown"),
                1,
                "outcome_unknown"
            )
        );
    }
    assert_eq!(fixture.claim(10).await.items.len(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn only_the_current_lease_can_begin_and_release_an_unsent_command() {
    let fixture = Fixture::open().await;
    fixture.admit_in("claim", "claim").await;
    let first = fixture.claim_one().await;
    let previous = fixture.repo.effect_claim(&first);
    expire(&fixture, "claim").await;
    assert!(
        previous
            .begin(&first.message_id, CommandEffect::Image, None)
            .await
            .is_err()
    );
    assert_eq!(recover(&fixture, 5, 1).await.retried, 1);
    let second = fixture.claim_one().await;
    let claim = fixture.repo.effect_claim(&second);
    assert!(
        previous
            .begin(&first.message_id, CommandEffect::Image, None)
            .await
            .is_err()
    );
    claim
        .begin(&second.message_id, CommandEffect::Image, None)
        .await
        .expect("begin");
    assert!(previous.not_sent(CommandEffect::Image).await.is_err());
    assert!(claim.not_sent(CommandEffect::Answer).await.is_err());
    claim.not_sent(CommandEffect::Image).await.expect("release");
    assert_eq!(fixture.settle(&second, retry()).await, Transition::Retry);
    let last = fixture.claim_one().await;
    fixture
        .repo
        .effect_claim(&last)
        .begin(&last.message_id, CommandEffect::Image, None)
        .await
        .expect("retry");
    fixture
        .repo
        .effect_claim(&last)
        .confirm_image()
        .await
        .expect("receipt");
    assert_eq!(
        fixture.settle(&last, Settlement::Succeeded).await,
        Transition::Succeeded
    );
    fixture.close().await;
}

#[tokio::test]
async fn failed_emoticon_is_permanent_on_stale_claim() {
    let fixture = Fixture::open().await;
    admit_emoticon_receipts(&fixture).await;
    let rejected = fixture
        .claim(10)
        .await
        .items
        .into_iter()
        .find(|item| item.message_id == "message:rejected")
        .expect("rejected");
    assert_eq!(
        fixture.settle(&rejected, Settlement::StaleClaim).await,
        Transition::Dead(DeadReason::Permanent)
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_full_page_of_live_draws_cannot_starve_later_expired_or_stale_items() {
    for (expired, ordinary, blocked) in [
        (false, "completed", "pending"),
        (true, "pending", "processing"),
    ] {
        let fixture = blocked_page(expired).await;
        assert_eq!(scan_pages(&fixture, expired).await, 1);
        assert_eq!(fixture.row("ordinary").await.status, ordinary);
        assert_eq!(fixture.row("blocked1").await.status, blocked);
        fixture.close().await;
    }
}

async fn blocked_page(expired: bool) -> Fixture {
    let fixture = Fixture::open().await;
    for id in ["blocked1", "blocked2", "ordinary"] {
        fixture.admit_in(id, id).await;
    }
    fixture.draws.block("blocked1");
    fixture.draws.block("blocked2");
    if expired {
        assert_eq!(fixture.claim(3).await.items.len(), 3);
        fixture
            .exec(
                "UPDATE iris_webhook_inbox SET lease_until=created_at-1000",
                vec![],
            )
            .await;
    }
    fixture
}

async fn scan_pages(fixture: &Fixture, expired: bool) -> usize {
    let cutoff = SystemTime::now() + Duration::from_secs(5);
    let mut count = 0;
    for _ in 0..3 {
        let result = if expired {
            recover(fixture, 5, 1).await
        } else {
            fixture
                .repo
                .mark_stale_before(cutoff, 1, None)
                .await
                .expect("sweep")
        };
        count += result.count();
    }
    count
}

#[tokio::test]
async fn every_settlement_checks_the_lease_before_changing_the_payload() {
    let fixture = Fixture::open().await;
    fixture.admit_in("same-token", "").await;
    let claim = fixture.claim_one().await;
    let now = SystemTime::now();
    let mut wrong = claim.clone();
    wrong.message_id = "message:different".to_owned();
    assert_cannot_settle(&fixture, &wrong, now).await;
    expire(&fixture, "same-token").await;
    assert_cannot_settle(&fixture, &claim, now).await;
    assert_eq!(fixture.row("same-token").await.status, "processing");
    assert_eq!(recover(&fixture, 5, 1).await.retried, 1);
    fixture.close().await;
}

async fn assert_cannot_settle(
    fixture: &Fixture,
    item: &crate::storage::webhook_inbox::Item,
    now: SystemTime,
) {
    let dead = Settlement::Retry {
        detail: "rejected",
        available_at: now,
        max_attempts: 5,
        terminal: Some(DeadReason::Permanent),
    };
    for settlement in [
        Settlement::Succeeded,
        retry(),
        dead,
        Settlement::Unattempted { available_at: now },
        Settlement::StaleClaim,
    ] {
        let error = fixture
            .repo
            .settle(item, settlement, None)
            .await
            .expect_err("lost ownership");
        assert_matches!(
            error,
            crate::storage::webhook_inbox::Error::ClaimLost,
            "{error}"
        );
    }
}

#[tokio::test]
async fn new_stale_rows_cannot_delay_revisiting_a_previously_live_draw_forever() {
    let fixture = Fixture::open().await;
    fixture.admit_in("held", "held").await;
    fixture.draws.block("held");
    let first = SystemTime::now() + Duration::from_secs(5);
    let scan = |before| fixture.repo.mark_stale_before(before, 1, None);
    assert_eq!(scan(first).await.expect("blocked").count(), 0);
    fixture
        .draws
        .evidence
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .blocked
        .clear();
    for seq in 1..=4 {
        let id = format!("new{seq}");
        fixture.admit_in(&id, &id).await;
        fixture
            .exec(
                "UPDATE iris_webhook_inbox SET created_at=created_at+10000 WHERE message_id=?1",
                vec![message_id(&id)],
            )
            .await;
        scan(first + Duration::from_secs(30)).await.expect("sweep");
    }
    assert_eq!(fixture.row("held").await.status, "completed");
    fixture.close().await;
}
