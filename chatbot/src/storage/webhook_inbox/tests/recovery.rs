use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::types::Value;

use super::{Fixture, Row, message_id, now_ms};
use crate::platform::errorchain::Chain;
use crate::storage::webhook_inbox::{ExpiredClaims, RecoveryResult};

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
    assert_eq!(recover(&fixture, 5, 10).await, RecoveryResult::default());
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
