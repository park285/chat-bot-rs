use std::time::{Duration, SystemTime};

use tokio::time::Instant;

use super::{Fixture, Row};
use crate::storage::webhook_inbox::{DeadReason, Settlement, Transition};

type DeadCase = (
    &'static str,
    &'static str,
    i64,
    Option<DeadReason>,
    DeadReason,
    &'static str,
);

const DEAD_CASES: [DeadCase; 4] = [
    (
        "unknown",
        " outcome_unknown ",
        5,
        Some(DeadReason::OutcomeUnknown),
        DeadReason::OutcomeUnknown,
        "outcome_unknown",
    ),
    (
        "permanent",
        "permanent",
        5,
        Some(DeadReason::Permanent),
        DeadReason::Permanent,
        "permanent",
    ),
    (
        "exhausted",
        "failed",
        1,
        None,
        DeadReason::MaxAttempts,
        "failed",
    ),
    (
        "silent",
        "",
        1,
        None,
        DeadReason::MaxAttempts,
        "max attempts exhausted",
    ),
];

const STALE: &str = "inbox age exceeded";

fn retry(detail: &str, available_at: SystemTime) -> Settlement<'_> {
    Settlement::Retry {
        detail,
        available_at,
        max_attempts: 5,
        terminal: None,
    }
}

#[tokio::test]
async fn success_after_retry_clears_the_last_error_once() {
    let fixture = Fixture::open().await;
    fixture.admit_in("done", "").await;
    let first = fixture.claim_one().await;
    assert_eq!(
        fixture
            .settle(&first, retry("  failed  ", SystemTime::now()))
            .await,
        Transition::Retry
    );
    assert_eq!(fixture.row("done").await, Row::pending(1, "failed", true));
    let second = fixture.claim_one().await;
    assert_eq!(second.attempts, 2);
    assert_eq!(
        fixture.settle(&second, Settlement::Succeeded).await,
        Transition::Succeeded
    );
    assert_eq!(
        fixture.row("done").await,
        Row::terminal("completed", None, 2, "")
    );
    let lost = fixture
        .repo
        .settle(&second, Settlement::Succeeded, None)
        .await
        .expect_err("claim already settled");
    assert!(lost.is_claim_lost(), "{lost}");
    fixture.close().await;
}

#[tokio::test]
async fn expired_settlement_deadline_leaves_the_claim_untouched() {
    let fixture = Fixture::open().await;
    fixture.admit_in("late", "").await;
    let item = fixture.claim_one().await;
    let expired = fixture
        .repo
        .settle(&item, Settlement::Succeeded, Some(Instant::now()))
        .await
        .expect_err("deadline already passed");
    assert_eq!(
        expired.to_string(),
        "webhook inbox write deadline expired before commit"
    );
    assert_eq!(fixture.row("late").await.status, "processing");
    assert_eq!(
        fixture.settle(&item, Settlement::Succeeded).await,
        Transition::Succeeded
    );
    fixture.close().await;
}

#[tokio::test]
async fn retry_waits_for_its_backoff() {
    let fixture = Fixture::open().await;
    fixture.admit_in("later", "").await;
    let item = fixture.claim_one().await;
    let later = SystemTime::now() + Duration::from_mins(1);
    fixture.settle(&item, retry("failed", later)).await;
    assert_eq!(fixture.claim(10).await.items.len(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn retry_dead_letters_unknown_permanent_and_exhausted_work() {
    let fixture = Fixture::open().await;
    for (id, detail, max_attempts, terminal, reason, terminal_reason) in DEAD_CASES {
        fixture.admit_in(id, id).await;
        let item = fixture.claim_one().await;
        let settlement = Settlement::Retry {
            detail,
            available_at: SystemTime::now(),
            max_attempts,
            terminal,
        };
        assert_eq!(
            fixture.settle(&item, settlement).await,
            Transition::Dead(reason),
            "{id}"
        );
        let expected = Row::terminal("manual_review", Some(terminal_reason), 1, detail.trim());
        assert_eq!(fixture.row(id).await, expected, "{id}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn unattempted_release_refunds_the_attempt_and_keeps_the_last_error() {
    let fixture = Fixture::open().await;
    fixture.admit_in("deferred", "").await;
    let first = fixture.claim_one().await;
    fixture
        .settle(&first, retry("failed", SystemTime::now()))
        .await;
    let second = fixture.claim_one().await;
    let released = Settlement::Unattempted {
        available_at: SystemTime::now(),
    };
    assert_eq!(
        fixture.settle(&second, released).await,
        Transition::Released
    );
    assert_eq!(
        fixture.row("deferred").await,
        Row::pending(1, "failed", false)
    );
    fixture.close().await;
}

#[tokio::test]
async fn retry_detail_is_trimmed_and_bounded_by_characters() {
    let fixture = Fixture::open().await;
    fixture.admit_in("long", "").await;
    let item = fixture.claim_one().await;
    let detail = format!("  {}  ", "가".repeat(1200));
    fixture
        .settle(&item, retry(&detail, SystemTime::now()))
        .await;
    assert_eq!(fixture.row("long").await.last_error, "가".repeat(1000));
    fixture.close().await;
}

#[tokio::test]
async fn stale_claim_completes_without_draw_evidence() {
    let fixture = Fixture::open().await;
    fixture.admit_in("stale", "").await;
    let item = fixture.claim_one().await;
    assert_eq!(
        fixture.settle(&item, Settlement::StaleClaim).await,
        Transition::Stale
    );
    assert_eq!(
        fixture.row("stale").await,
        Row::terminal("completed", Some(STALE), 1, STALE)
    );
    fixture.close().await;
}

#[tokio::test]
async fn stale_claim_follows_durable_draw_evidence() {
    let fixture = Fixture::open().await;
    let cases = [
        (
            "started",
            "provider_started",
            Transition::Dead(DeadReason::OutcomeUnknown),
            Row::terminal(
                "manual_review",
                Some("outcome_unknown"),
                1,
                "outcome_unknown",
            ),
        ),
        (
            "handed",
            "handoff_completed",
            Transition::Succeeded,
            Row::terminal("completed", None, 1, ""),
        ),
    ];
    for (id, state, transition, row) in cases {
        fixture.admit_in(id, id).await;
        let item = fixture.claim_one().await;
        fixture.draws.record(id, state);
        assert_eq!(
            fixture.settle(&item, Settlement::StaleClaim).await,
            transition,
            "{id}"
        );
        assert_eq!(fixture.row(id).await, row, "{id}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn stale_claim_rejects_a_former_owner() {
    let fixture = Fixture::open().await;
    fixture.admit_in("owned", "").await;
    let mut former = fixture.claim_one().await;
    former.claim_token = "0".repeat(32);
    let lost = fixture
        .repo
        .settle(&former, Settlement::StaleClaim, None)
        .await
        .expect_err("former owner cannot settle");
    assert!(lost.is_claim_lost(), "{lost}");
    assert_eq!(fixture.row("owned").await.status, "processing");
    fixture.close().await;
}
