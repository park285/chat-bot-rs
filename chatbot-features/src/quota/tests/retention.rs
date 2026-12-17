use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::types::Value;

use super::{Draw, Fixture, USER, now_ms, text};
use crate::quota::{expire_due_draw_claims, prune_terminal_draw_operations, prune_usage_before};

#[tokio::test]
async fn due_claims_expire_with_refunds_for_unattempted_draws() {
    let fixture = Fixture::open(5).await;
    for (message_id, state, expires_in_ms) in [
        ("due-reserved", "reserved", -1_000),
        ("due-started", "provider_started", -500),
        ("live", "reserved", 60_000),
    ] {
        fixture
            .insert_draw(&Draw {
                message_id,
                state,
                charged: true,
                expires_in_ms,
            })
            .await;
    }
    fixture.set_usage(3).await;
    let expired = expire_due_draw_claims(&fixture.state.db, 10, None)
        .await
        .expect("expire");
    assert_eq!(expired, 2);
    assert_eq!(fixture.draw_state("due-reserved").await, "released");
    assert_eq!(fixture.draw_state("due-started").await, "outcome_unknown");
    assert_eq!(fixture.draw_state("live").await, "reserved");
    assert_eq!(fixture.usage().await, 2);
    let reason: String = fixture
        .scalar(
            "SELECT terminal_reason FROM draw_operations WHERE message_id = 'due-reserved'",
            Vec::new(),
        )
        .await;
    assert_eq!(reason, "unattempted_lease_expired");
    assert_eq!(
        expire_due_draw_claims(&fixture.state.db, 10, None)
            .await
            .expect("again"),
        0
    );
    fixture.close().await;
}

#[tokio::test]
async fn due_claim_expiry_is_bounded() {
    let fixture = Fixture::open(5).await;
    for message_id in ["a", "b", "c"] {
        fixture
            .insert_draw(&Draw {
                message_id,
                state: "provider_started",
                charged: false,
                expires_in_ms: -1_000,
            })
            .await;
    }
    let db = &fixture.state.db;
    let rounds = [
        expire_due_draw_claims(db, 2, None).await.expect("first"),
        expire_due_draw_claims(db, 2, None).await.expect("second"),
        expire_due_draw_claims(db, 0, None).await.expect("empty"),
    ];
    assert_eq!(rounds, [2, 1, 0]);
    fixture.close().await;
}

#[tokio::test]
async fn terminal_draws_are_pruned_unless_the_inbox_still_references_them() {
    let fixture = Fixture::open(5).await;
    for message_id in ["old", "kept", "referenced"] {
        fixture
            .insert_draw(&Draw {
                message_id,
                state: "handoff_completed",
                charged: false,
                expires_in_ms: 0,
            })
            .await;
    }
    fixture
        .exec(
            "UPDATE draw_operations SET terminal_at = ?1 WHERE message_id IN ('old', 'referenced')",
            vec![Value::Integer(now_ms() - 10_000)],
        )
        .await;
    fixture
        .exec(
            "INSERT INTO iris_webhook_inbox (scope, message_id, ordering_key, payload, status, attempts, available_at, created_at, updated_at) VALUES ('chatbotrs', 'referenced', 'k', '{}', 'pending', 0, ?1, ?1, ?1)",
            vec![Value::Integer(now_ms())],
        )
        .await;
    let before = SystemTime::now() - Duration::from_secs(5);
    let pruned = prune_terminal_draw_operations(&fixture.state.db, before, 10, None)
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    let remaining: i64 = fixture
        .scalar("SELECT count(*) FROM draw_operations", Vec::new())
        .await;
    assert_eq!(remaining, 2);
    fixture.close().await;
}

#[tokio::test]
async fn usage_before_a_kst_day_is_pruned_unless_a_charged_draw_is_unresolved() {
    let fixture = Fixture::open(5).await;
    for (user_id, date) in [
        ("old", "2020-01-01"),
        (USER, "2020-01-02"),
        ("new", "2999-01-01"),
    ] {
        fixture
            .exec(
                "INSERT INTO image_quota_usage (user_id, used_date, usage_count) VALUES (?1, ?2, 1)",
                vec![text(user_id), text(date)],
            )
            .await;
    }
    fixture
        .insert_draw(&Draw {
            message_id: "unresolved",
            state: "outcome_unknown",
            charged: true,
            expires_in_ms: 0,
        })
        .await;
    fixture
        .exec(
            "UPDATE draw_operations SET quota_date = '2020-01-02' WHERE message_id = 'unresolved'",
            Vec::new(),
        )
        .await;
    let pruned = prune_usage_before(&fixture.state.db, SystemTime::now(), 10, None)
        .await
        .expect("prune usage");
    assert_eq!(pruned, 1);
    let dates: String = fixture
        .scalar(
            "SELECT group_concat(used_date, ',') FROM (SELECT used_date FROM image_quota_usage ORDER BY used_date)",
            Vec::new(),
        )
        .await;
    assert_eq!(dates, "2020-01-02,2999-01-01");
    fixture.close().await;
}
