use std::time::{Duration, UNIX_EPOCH};

use chatbot_state::testsupport::text;
use sqlitedb::rusqlite::types::Value;

use super::{Fixture, answer_reply, july_eighteenth};
use crate::usage::{prune_ledger_before, prune_replies_before, prune_session_deletions_before};

const REPLY: &str = "INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, state, created_at, delivered_at, terminal_at) VALUES (?1, 'user-1', 'room-1', '', 0, 'request-' || ?1, 'reply', '', 0, 0, 0, 0, 0, '', ?2, ?3, ?4, ?5)";
const BUSY: &str = "INSERT INTO iris_webhook_inbox (scope, message_id, ordering_key, payload, available_at, created_at, updated_at) VALUES ('chatbotrs', ?1, 'room-1', '{\"kind\":\"message\"}', 0, 0, 0)";
const REMAINING: &str =
    "SELECT canonical_message_id FROM question_reply_outbox ORDER BY canonical_message_id";
const TOMBSTONES: &str = "SELECT session_id FROM session_deletion_tombstones ORDER BY session_id";
const LEDGER: &str =
    "SELECT canonical_message_id FROM ai_usage_ledger ORDER BY canonical_message_id";

type Times = (i64, Option<i64>, Option<i64>);
type Seeded = (&'static str, &'static str, Times);

const REPLIES: [Seeded; 10] = [
    ("active-busy-3", "staged", (3, None, None)),
    ("active-busy-4", "delivered", (4, Some(5), None)),
    ("active-10", "staged", (10, None, None)),
    ("active-30", "delivered", (30, Some(31), None)),
    ("active-retained-150", "delivered", (150, Some(151), None)),
    ("terminal-busy-5", "finalized", (1, Some(2), Some(5))),
    ("terminal-busy-6", "blocked", (1, None, Some(6))),
    ("terminal-10", "finalized", (1, Some(2), Some(10))),
    ("terminal-40", "canceled", (2, None, Some(40))),
    (
        "terminal-retained-200",
        "finalized",
        (1, Some(2), Some(200)),
    ),
];

fn optional(value: Option<i64>) -> Value {
    value.map_or(Value::Null, Value::Integer)
}

async fn ids(fixture: &Fixture, sql: &'static str) -> Vec<String> {
    fixture
        .rows(sql, Vec::new())
        .await
        .into_iter()
        .map(|row| match row.first() {
            Some(Value::Text(id)) => id.clone(),
            other => panic!("unexpected id column {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn reply_prune_takes_the_oldest_idle_rows_across_states() {
    let fixture = Fixture::open().await;
    for (id, state, (created, delivered, terminal)) in REPLIES {
        let args = vec![
            text(id),
            text(state),
            Value::Integer(created),
            optional(delivered),
            optional(terminal),
        ];
        fixture.exec(REPLY, args).await;
        if id.contains("busy") {
            fixture.exec(BUSY, vec![text(id)]).await;
        }
    }
    let before = UNIX_EPOCH + Duration::from_millis(100);
    let mut pruned = Vec::new();
    for _ in 0..3 {
        pruned.push(
            prune_replies_before(&fixture.state.db, before, 2, None)
                .await
                .expect("prune"),
        );
    }
    assert_eq!(pruned, [2, 2, 0]);
    let want = [
        "active-busy-3",
        "active-busy-4",
        "active-retained-150",
        "terminal-busy-5",
        "terminal-busy-6",
        "terminal-retained-200",
    ];
    assert_eq!(ids(&fixture, REMAINING).await, want);
    fixture.state.close().await;
}

#[tokio::test]
async fn tombstone_prune_keeps_live_metadata_and_pending_deletions() {
    let fixture = Fixture::open().await;
    fixture
        .seed_session(["session-kept", "room-1", "user-1", ""], 1)
        .await;
    fixture.begin_deletion("session-pending").await;
    for session in ["session-gone", "session-kept"] {
        fixture.delete_session(session).await;
    }
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    let pruned = prune_session_deletions_before(&fixture.state.db, later, 10, None)
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    assert_eq!(
        ids(&fixture, TOMBSTONES).await,
        ["session-kept", "session-pending"]
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn ledger_prune_compares_kst_dates() {
    let fixture = Fixture::open().await;
    fixture
        .stage(answer_reply("ledger", 7))
        .await
        .expect("stage");
    let same_day = prune_ledger_before(&fixture.state.db, july_eighteenth(), 10, None)
        .await
        .expect("prune");
    assert_eq!(same_day, 0);
    assert_eq!(ids(&fixture, LEDGER).await, ["ledger"]);
    let next_day = july_eighteenth() + Duration::from_hours(24);
    let pruned = prune_ledger_before(&fixture.state.db, next_day, 10, None)
        .await
        .expect("prune");
    assert_eq!(pruned, 1);
    assert_eq!(ids(&fixture, LEDGER).await, Vec::<String>::new());
    fixture.state.close().await;
}
