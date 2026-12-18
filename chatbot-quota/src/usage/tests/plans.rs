use chatbot_state::storage::delivery::CLEAR_REPLY;
use chatbot_state::testsupport::text;
use sqlitedb::rusqlite::types::Value;

use super::Fixture;
use crate::usage::queries::{
    BLOCK_REPLY, CANCEL_SESSION_REPLIES, DAILY_USAGE, LOAD_REPLY, MARK_REPLY_DELIVERED,
    PRUNE_REPLIES, STAGE_REPLY,
};

async fn plan(fixture: &Fixture, sql: &str, args: Vec<Value>) -> Vec<String> {
    fixture
        .rows(&format!("EXPLAIN QUERY PLAN {sql}"), args)
        .await
        .into_iter()
        .filter_map(|row| match row.into_iter().nth(3) {
            Some(Value::Text(detail)) => Some(detail),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn daily_usage_reads_only_the_covering_index() {
    let fixture = Fixture::open().await;
    let details = plan(
        &fixture,
        DAILY_USAGE,
        vec![text("user-1"), text("2026-07-18")],
    )
    .await;
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("COVERING INDEX idx_ai_usage_ledger_user_date")),
        "{details:?}"
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn session_cancel_searches_the_active_session_index() {
    let fixture = Fixture::open().await;
    let details = plan(
        &fixture,
        CANCEL_SESSION_REPLIES,
        vec![text("session-1"), Value::Integer(0)],
    )
    .await;
    let want = "SEARCH question_reply_outbox USING INDEX idx_question_reply_outbox_active_session (active_session_id=?)";
    assert!(details.iter().any(|detail| detail == want), "{details:?}");
    fixture.state.close().await;
}

async fn assert_pk_outbox_plans(fixture: &Fixture) {
    let pk_queries = [
        ("load_reply", LOAD_REPLY, vec![text("message:1")]),
        (
            "clear_reply",
            CLEAR_REPLY,
            vec![text("message:1"), Value::Integer(100)],
        ),
        (
            "mark_reply_delivered",
            MARK_REPLY_DELIVERED,
            vec![text("message:1"), Value::Integer(100)],
        ),
        (
            "block_reply",
            BLOCK_REPLY,
            vec![text("message:1"), Value::Integer(100)],
        ),
    ];
    let pk_search = "SEARCH question_reply_outbox USING INDEX sqlite_autoindex_question_reply_outbox_1 (canonical_message_id=?)";
    for (label, sql, args) in pk_queries {
        let details = plan(fixture, sql, args).await;
        assert!(
            details.iter().any(|detail| detail.contains(pk_search)),
            "{label}: {details:?}"
        );
        assert!(
            !details.iter().any(|detail| detail.contains("SCAN ")),
            "{label}: {details:?}"
        );
    }
}

fn sample_stage_args() -> Vec<Value> {
    vec![
        text("message:new"),
        text("user-1"),
        text("room-1"),
        text(""),
        Value::Integer(0),
        text("req-new"),
        text("reply"),
        text("storage"),
        text(""),
        text(""),
        text(""),
        Value::Blob(Vec::new()),
        Value::Integer(1),
        Value::Integer(2),
        Value::Integer(3),
        Value::Integer(0),
        Value::Integer(0),
        text("model-a"),
        text("session-1"),
        text(""),
        text("answer"),
        Value::Integer(0),
        Value::Integer(100),
        text("miku"),
        Value::Integer(0),
    ]
}

async fn assert_stage_and_cancel_plans(fixture: &Fixture) {
    let cancel = plan(
        fixture,
        CANCEL_SESSION_REPLIES,
        vec![text("session-1"), Value::Integer(100)],
    )
    .await;
    let cancel_want = "SEARCH question_reply_outbox USING INDEX idx_question_reply_outbox_active_session (active_session_id=?)";
    assert!(
        cancel.iter().any(|detail| detail == cancel_want),
        "cancel_session_replies: {cancel:?}"
    );
    let stage = plan(fixture, STAGE_REPLY, sample_stage_args()).await;
    let tomb_search = "SEARCH session_deletion_tombstones USING INDEX sqlite_autoindex_session_deletion_tombstones_1 (session_id=?)";
    assert!(
        stage.iter().any(|detail| detail.contains(tomb_search)),
        "stage_reply: {stage:?}"
    );
    assert!(
        !stage.iter().any(|detail| {
            detail.contains("SCAN question_reply_outbox")
                || detail.contains("SCAN session_deletion_tombstones")
        }),
        "stage_reply: {stage:?}"
    );
}

async fn assert_prune_outbox_plan(fixture: &Fixture) {
    let prune = plan(
        fixture,
        PRUNE_REPLIES,
        vec![Value::Integer(1_000), Value::Integer(100)],
    )
    .await;
    assert!(
        prune
            .iter()
            .any(|detail| detail.contains("idx_question_reply_outbox_active_retention")),
        "prune_replies active: {prune:?}"
    );
    assert!(
        prune
            .iter()
            .any(|detail| detail.contains("idx_question_reply_outbox_terminal_retention")),
        "prune_replies terminal: {prune:?}"
    );
}

async fn assert_outbox_plans(fixture: &Fixture) {
    assert_pk_outbox_plans(fixture).await;
    assert_stage_and_cancel_plans(fixture).await;
    assert_prune_outbox_plan(fixture).await;
}

#[tokio::test]
async fn outbox_reply_queries_use_indexed_paths_before_and_after_analyze() {
    let fixture = Fixture::open().await;
    assert_outbox_plans(&fixture).await;
    fixture
        .exec(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 64)
             INSERT INTO question_reply_outbox (
                 canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id,
                 reply_text, storage_text, input_tokens, output_tokens, total_tokens,
                 cached_input_tokens, reasoning_output_tokens, model, active_session_id,
                 session_thread_id, reply_kind, state, created_at, delivered_at, terminal_at, persona
             )
             SELECT
                 'msg-' || n,
                 'user-' || (n % 8),
                 'room-1',
                 '',
                 0,
                 'req-' || n,
                 'reply',
                 'storage',
                 1, 2, 3, 0, 0,
                 'model-a',
                 'session-' || (n % 16),
                 '',
                 'answer',
                 CASE n % 4 WHEN 0 THEN 'staged' WHEN 1 THEN 'delivered' WHEN 2 THEN 'finalized' ELSE 'canceled' END,
                 n * 10,
                 CASE WHEN n % 4 IN (1, 2) THEN n * 10 + 1 END,
                 CASE WHEN n % 4 IN (2, 3) THEN n * 10 + 2 END,
                 CASE n % 3 WHEN 0 THEN 'default' WHEN 1 THEN 'miku' ELSE 'sosuke' END
             FROM seq",
            Vec::new(),
        )
        .await;
    fixture.exec("ANALYZE", Vec::new()).await;
    assert_outbox_plans(&fixture).await;
    fixture.state.close().await;
}
