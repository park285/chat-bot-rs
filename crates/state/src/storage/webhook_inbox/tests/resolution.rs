use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;

use super::{Fixture, now_ms};
use crate::storage::webhook_inbox::{DeadResolution, Error, resolve_dead};

type Snapshot = Vec<Vec<(String, Value)>>;
type InputCase<'a> = (&'a [i64], &'a str, &'a str);

const OPERATOR: &str = "kapu";
const BATCH: [i64; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
const INBOX_SNAPSHOT: &str = "SELECT inbox.*, metadata.* FROM iris_webhook_inbox AS inbox JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id ORDER BY inbox.id";
const OUTBOX_SNAPSHOT: &str = "SELECT * FROM question_reply_outbox ORDER BY canonical_message_id";
const WITHOUT_OUTBOX: &str =
    "DELETE FROM question_reply_outbox WHERE canonical_message_id = 'message:resolution-8'";
const LATE_OUTBOX: &str = "INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, created_at) SELECT 'message:resolution-8', user_id, room_id, thread_id, thread_scope, 'request-late', 'late reply', storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, created_at FROM question_reply_outbox WHERE canonical_message_id = 'message:resolution-7'";
const UNSAFE: &str = "resolve webhook inbox dead rows: dead resolution preconditions failed";
const OUTBOX_REQUIRED: &str = "resolve webhook inbox dead rows: dead resolution requires a reply outbox for every inbox row unless --allow-missing-outbox is given";
const SEED_INBOX: &str = "WITH RECURSIVE series(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM series WHERE value < 9) INSERT INTO iris_webhook_inbox (scope, id, message_id, ordering_key, payload, status, attempts, terminal_at, terminal_reason, available_at, created_at, updated_at) SELECT 'chatbotrs', value, 'message:resolution-' || value, 'room', '{}', 'manual_review', 6, ?1, 'synthetic permanent failure', ?2, ?2, ?2 FROM series";
const SEED_METADATA: &str = "INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, last_error) SELECT id, terminal_reason FROM iris_webhook_inbox";
const SEED_OUTBOX: &str = "WITH RECURSIVE series(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM series WHERE value < 9) INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, state, terminal_at, created_at) SELECT 'message:resolution-' || value, 'user', 'room', '', 0, 'request-' || value, 'synthetic retained reply ' || value, 'synthetic storage', 10, 20, 30, 0, 0, 'test-model', CASE WHEN value = 3 THEN 'blocked' ELSE 'staged' END, CASE WHEN value = 3 THEN ?1 END, ?2 FROM series";

impl Fixture {
    async fn seed_dead_resolution(&self) {
        let now = now_ms();
        let hours_ago = |hours: i64| Value::Integer(now - hours * 3_600_000);
        self.exec(SEED_INBOX, vec![hours_ago(2), Value::Integer(now)])
            .await;
        self.exec(SEED_METADATA, Vec::new()).await;
        self.exec(SEED_OUTBOX, vec![hours_ago(1), Value::Integer(now)])
            .await;
    }

    async fn batch(&self, sql: &str) {
        let sql = sql.to_owned();
        self.state
            .db
            .write(WriteOptions::default(), move |tx| tx.execute_batch(&sql))
            .await
            .expect("execute test batch");
    }

    async fn snapshot(&self, sql: &'static str) -> Snapshot {
        self.state
            .db
            .read(move |connection| {
                let mut statement = connection
                    .prepare(sql)
                    .map_err(Error::sql("prepare snapshot"))?;
                let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
                statement
                    .query_map([], |row| {
                        columns
                            .iter()
                            .enumerate()
                            .map(|(index, name)| Ok((name.clone(), row.get(index)?)))
                            .collect()
                    })
                    .map_err(Error::sql("query snapshot"))?
                    .collect::<Result<Snapshot, _>>()
                    .map_err(Error::sql("scan snapshot"))
            })
            .await
            .expect("read snapshot")
    }

    async fn resolution_rows(&self) -> (Snapshot, Snapshot) {
        (
            self.snapshot(INBOX_SNAPSHOT).await,
            self.snapshot(OUTBOX_SNAPSHOT).await,
        )
    }

    async fn resolution_evidence(&self) -> (Snapshot, Snapshot) {
        let (inbox, outbox) = self.resolution_rows().await;
        (mask(inbox, resolved_columns), mask(outbox, blocked_columns))
    }

    async fn resolve(&self, ids: &[i64], operator: &str) -> Result<DeadResolution, String> {
        self.resolve_in(ids, operator, false).await
    }

    async fn resolve_in(
        &self,
        ids: &[i64],
        operator: &str,
        allow_missing_outbox: bool,
    ) -> Result<DeadResolution, String> {
        resolve_dead(&self.state.db, ids, operator, allow_missing_outbox)
            .await
            .map_err(|error| error.to_string())
    }

    async fn unresolved(&self) -> (usize, usize) {
        let terminal = self.repo.terminal_backlog().await.expect("backlog");
        (terminal.dead, terminal.unresolved_dead)
    }
}

fn field<'a>(row: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    row.iter()
        .find_map(|(column, value)| (column == name).then_some(value))
}

fn mask(
    snapshot: Snapshot,
    masked: impl Fn(&[(String, Value)]) -> &'static [&'static str],
) -> Snapshot {
    snapshot
        .into_iter()
        .map(|row| {
            let hidden = masked(&row);
            row.into_iter()
                .filter(|(column, _)| !hidden.contains(&column.as_str()))
                .collect()
        })
        .collect()
}

fn resolved_columns(row: &[(String, Value)]) -> &'static [&'static str] {
    if matches!(field(row, "id"), Some(Value::Integer(id)) if *id <= 8) {
        &["resolved_at", "resolved_by", "resolution_disposition"]
    } else {
        &[]
    }
}

fn blocked_columns(row: &[(String, Value)]) -> &'static [&'static str] {
    match field(row, "canonical_message_id") {
        Some(Value::Text(id)) if id == "message:resolution-9" => &[],
        _ => &["state", "terminal_at"],
    }
}

fn unchecked(statement: &str) -> String {
    format!(
        "PRAGMA ignore_check_constraints = ON; {statement}; PRAGMA ignore_check_constraints = OFF"
    )
}

async fn seeded_with(setup: &str) -> Fixture {
    let fixture = Fixture::open().await;
    fixture.seed_dead_resolution().await;
    fixture.batch(setup).await;
    fixture
}

fn assert_rejected(result: &Result<DeadResolution, String>, want: &str, context: &str) {
    match result {
        Err(failed) => assert!(failed.contains(want), "{context}: {failed}"),
        Ok(resolved) => panic!("{context}: resolved {resolved:?}"),
    }
}

async fn assert_fails_without_changes(setup: &str, want: &str) {
    let fixture = seeded_with(setup).await;
    let before = fixture.resolution_rows().await;
    for allow_missing_outbox in [false, true] {
        let result = fixture
            .resolve_in(&BATCH, OPERATOR, allow_missing_outbox)
            .await;
        assert_rejected(&result, want, setup);
        assert_eq!(fixture.resolution_rows().await, before, "{setup}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn resolves_dead_rows_preserving_evidence_and_is_idempotent() {
    let fixture = Fixture::open().await;
    fixture.seed_dead_resolution().await;
    let evidence = fixture.resolution_evidence().await;
    fixture
        .batch("CREATE TRIGGER forbid_blocked_rewrite BEFORE UPDATE ON question_reply_outbox WHEN OLD.canonical_message_id = 'message:resolution-3' BEGIN SELECT RAISE(ABORT, 'already blocked outbox row rewritten'); END")
        .await;
    let resolved = fixture
        .resolve(&[8, 7, 6, 5, 4, 3, 2, 1], " \tkapu\n")
        .await
        .expect("resolve dead rows");
    assert_eq!(
        resolved,
        DeadResolution {
            target_rows: 8,
            newly_resolved_rows: 8,
            newly_blocked_rows: 7,
            rows_without_outbox: 0,
        }
    );
    assert_eq!(fixture.resolution_evidence().await, evidence);
    assert_eq!(
        fixture.count("SELECT count(*) FROM iris_webhook_inbox JOIN chatbot_webhook_inbox_metadata ON inbox_id = id WHERE id BETWEEN 1 AND 8 AND status = 'manual_review' AND resolved_at IS NOT NULL AND resolved_by = 'kapu' AND resolution_disposition = 'closed_without_replay'").await,
        8
    );
    assert_eq!(
        fixture.count("SELECT count(*) FROM question_reply_outbox WHERE canonical_message_id <> 'message:resolution-9' AND state = 'blocked' AND terminal_at IS NOT NULL AND delivered_at IS NULL").await,
        8
    );
    assert_resolved_backlog(&fixture).await;
    assert_repeat_is_noop(&fixture).await;
    fixture.close().await;
}

async fn assert_resolved_backlog(fixture: &Fixture) {
    let terminal = fixture
        .repo
        .terminal_backlog()
        .await
        .expect("terminal backlog");
    assert_eq!((terminal.dead, terminal.unresolved_dead), (9, 1));
    assert!(
        terminal.oldest_dead_age >= Duration::from_hours(2),
        "{terminal:?}"
    );
    let active = fixture.repo.active_backlog().await.expect("active backlog");
    assert_eq!(active.oldest_retry_age, Duration::ZERO);
}

async fn assert_repeat_is_noop(fixture: &Fixture) {
    let before = fixture.resolution_rows().await;
    for table in [
        "iris_webhook_inbox",
        "chatbot_webhook_inbox_metadata",
        "question_reply_outbox",
    ] {
        fixture
            .batch(&format!("CREATE TRIGGER forbid_rewrite_{table} BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT, 'resolution rewrote {table}'); END"))
            .await;
    }
    let repeated = fixture
        .resolve(&BATCH, OPERATOR)
        .await
        .expect("repeat resolution");
    assert_eq!(
        repeated,
        DeadResolution {
            target_rows: 8,
            ..DeadResolution::default()
        }
    );
    assert_eq!(fixture.resolution_rows().await, before);
}

#[tokio::test]
async fn resolved_rows_keep_terminal_retention() {
    let fixture = Fixture::open().await;
    fixture.seed_dead_resolution().await;
    fixture
        .exec(
            "UPDATE iris_webhook_inbox SET terminal_at = ?1 WHERE id IN (1, 2)",
            vec![Value::Integer(now_ms() - 8 * 24 * 3_600_000)],
        )
        .await;
    fixture
        .resolve(&BATCH, OPERATOR)
        .await
        .expect("resolve dead rows");
    let pruned = fixture
        .repo
        .prune_terminal_before(SystemTime::now() - Duration::from_hours(168), 100, None)
        .await
        .expect("prune terminal rows");
    assert_eq!(pruned, 2);
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM iris_webhook_inbox WHERE status = 'manual_review'")
            .await,
        7
    );
    fixture.close().await;
}

#[tokio::test]
async fn rejects_invalid_input_without_changes() {
    let fixture = Fixture::open().await;
    fixture.seed_dead_resolution().await;
    let before = fixture.resolution_rows().await;
    let long = "k".repeat(129);
    let cases: [InputCase<'_>; 9] = [
        (&[], OPERATOR, "dead resolution requires 1..8 positive IDs"),
        (&[1, 0], OPERATOR, "positive IDs"),
        (&[1, -2], OPERATOR, "positive IDs"),
        (&[1, 2, 1], OPERATOR, "dead resolution IDs must be unique"),
        (&[1, 2, 3, 4, 5, 6, 7, 8, 9], OPERATOR, "positive IDs"),
        (
            &BATCH,
            "",
            "dead resolution operator must contain 1..128 trimmed characters",
        ),
        (&BATCH, " \t\n\r\u{c}\u{b}", "operator"),
        (&BATCH, &long, "operator"),
        (
            &[1, 2, 3, 4, 5, 6, 7, 99],
            OPERATOR,
            "resolve webhook inbox dead rows: dead resolution requires every inbox row to exist",
        ),
    ];
    for (ids, operator, want) in cases {
        let failed = fixture
            .resolve(ids, operator)
            .await
            .expect_err("invalid input");
        assert!(failed.contains(want), "{ids:?} {operator:?}: {failed}");
        assert_eq!(fixture.resolution_rows().await, before);
    }
    fixture.close().await;
}

#[tokio::test]
async fn rejects_unsafe_rows_without_changes() {
    let checked = [
        "UPDATE iris_webhook_inbox SET status = 'pending', terminal_at = NULL, terminal_reason = NULL WHERE id = 8",
        "UPDATE question_reply_outbox SET state = 'delivered', delivered_at = 1 WHERE canonical_message_id = 'message:resolution-8'",
        "UPDATE question_reply_outbox SET state = 'finalized', delivered_at = 1, terminal_at = 1 WHERE canonical_message_id = 'message:resolution-8'",
        "UPDATE question_reply_outbox SET state = 'canceled', terminal_at = 1 WHERE canonical_message_id = 'message:resolution-8'",
        "UPDATE question_reply_outbox SET artifact_format = 'html', artifact_file_name = 'reply.html', artifact_content_type = 'text/html', artifact_content = CAST('content' AS BLOB) WHERE canonical_message_id = 'message:resolution-8'",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1, resolved_by = 'other', resolution_disposition = 'closed_without_replay' WHERE inbox_id = 3",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1, resolved_by = 'kapu', resolution_disposition = 'closed_without_replay' WHERE inbox_id = 8",
    ];
    let unchecked_cases = [
        "UPDATE question_reply_outbox SET terminal_at = NULL WHERE canonical_message_id = 'message:resolution-3'",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1 WHERE inbox_id = 8",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1, resolved_by = 'kapu', resolution_disposition = 'replayed' WHERE inbox_id = 3",
    ];
    let setups = checked
        .into_iter()
        .map(str::to_owned)
        .chain(unchecked_cases.into_iter().map(unchecked));
    for setup in setups {
        assert_fails_without_changes(&setup, UNSAFE).await;
    }
}

#[tokio::test]
async fn rejects_unsafe_rows_without_an_outbox_even_when_allowed() {
    let checked = [
        "UPDATE iris_webhook_inbox SET status = 'pending', terminal_at = NULL, terminal_reason = NULL WHERE id = 8",
        "UPDATE iris_webhook_inbox SET status = 'processing', claim_token = 'live', lease_until = 1, terminal_at = NULL, terminal_reason = NULL WHERE id = 8",
        "UPDATE iris_webhook_inbox SET status = 'completed' WHERE id = 8",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1, resolved_by = 'other', resolution_disposition = 'closed_without_replay' WHERE inbox_id = 8",
        "UPDATE question_reply_outbox SET state = 'delivered', delivered_at = 1 WHERE canonical_message_id = 'message:resolution-7'",
    ];
    let unchecked_cases = [
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1 WHERE inbox_id = 8",
        "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = 1, resolved_by = 'kapu', resolution_disposition = 'replayed' WHERE inbox_id = 8",
    ];
    let setups = checked
        .into_iter()
        .map(str::to_owned)
        .chain(unchecked_cases.into_iter().map(unchecked));
    for setup in setups {
        assert_fails_without_changes(&format!("{WITHOUT_OUTBOX}; {setup}"), UNSAFE).await;
    }
}

#[tokio::test]
async fn a_row_without_an_outbox_closes_only_when_allowed() {
    let fixture = seeded_with(WITHOUT_OUTBOX).await;
    let before = fixture.resolution_rows().await;
    let evidence = fixture.resolution_evidence().await;
    let refused = fixture.resolve(&[8], OPERATOR).await;
    assert_rejected(&refused, OUTBOX_REQUIRED, "unresolved");
    assert_eq!(fixture.resolution_rows().await, before);
    assert_eq!(fixture.unresolved().await, (9, 9));

    let resolved = fixture.resolve_in(&[8], OPERATOR, true).await;
    let closed = DeadResolution {
        target_rows: 1,
        newly_resolved_rows: 1,
        newly_blocked_rows: 0,
        rows_without_outbox: 1,
    };
    assert_eq!(resolved, Ok(closed));
    assert_eq!(fixture.unresolved().await, (9, 8));
    assert_eq!(fixture.resolution_evidence().await, evidence);
    let after = fixture.resolution_rows().await;
    assert_eq!(after.1, before.1);

    let repeated = fixture.resolve_in(&[8], OPERATOR, true).await;
    let unchanged = DeadResolution {
        newly_resolved_rows: 0,
        ..closed
    };
    assert_eq!(repeated, Ok(unchanged));
    let refused = fixture.resolve(&[8], OPERATOR).await;
    assert_rejected(&refused, OUTBOX_REQUIRED, "resolved");
    let refused = fixture.resolve_in(&[8], "other", true).await;
    assert_rejected(&refused, UNSAFE, "different operator");
    assert_eq!(fixture.resolution_rows().await, after);
    fixture.close().await;
}

#[tokio::test]
async fn a_mixed_batch_closes_every_row_and_blocks_the_staged_reply() {
    let fixture = seeded_with(WITHOUT_OUTBOX).await;
    let before = fixture.resolution_rows().await;
    let refused = fixture.resolve(&[7, 8], OPERATOR).await;
    assert_rejected(&refused, OUTBOX_REQUIRED, "mixed batch");
    assert_eq!(fixture.resolution_rows().await, before);

    let resolved = fixture.resolve_in(&[7, 8], OPERATOR, true).await;
    assert_eq!(
        resolved,
        Ok(DeadResolution {
            target_rows: 2,
            newly_resolved_rows: 2,
            newly_blocked_rows: 1,
            rows_without_outbox: 1,
        })
    );
    assert_eq!(fixture.unresolved().await, (9, 7));
    assert_eq!(
        fixture.count("SELECT count(*) FROM question_reply_outbox WHERE canonical_message_id = 'message:resolution-7' AND state = 'blocked' AND terminal_at IS NOT NULL").await,
        1
    );
    assert_eq!(
        fixture
            .count("SELECT count(*) FROM question_reply_outbox")
            .await,
        8
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_resolved_row_whose_outbox_appears_later_is_rejected() {
    let fixture = seeded_with(WITHOUT_OUTBOX).await;
    fixture
        .resolve_in(&[8], OPERATOR, true)
        .await
        .expect("close without outbox");
    fixture.batch(LATE_OUTBOX).await;
    let before = fixture.resolution_rows().await;
    for allow_missing_outbox in [false, true] {
        let refused = fixture
            .resolve_in(&[8], OPERATOR, allow_missing_outbox)
            .await;
        assert_rejected(&refused, UNSAFE, "late outbox");
        assert_eq!(fixture.resolution_rows().await, before);
    }
    fixture.close().await;
}

#[tokio::test]
async fn rolls_back_on_count_or_postcondition_failure() {
    let cases = [
        (
            "CREATE TRIGGER test_resolution BEFORE UPDATE ON question_reply_outbox WHEN NEW.canonical_message_id = 'message:resolution-8' BEGIN SELECT RAISE(IGNORE); END",
            "dead resolution outbox update count mismatch",
        ),
        (
            "CREATE TRIGGER test_resolution BEFORE UPDATE ON chatbot_webhook_inbox_metadata WHEN NEW.inbox_id = 8 BEGIN SELECT RAISE(IGNORE); END",
            "dead resolution inbox update count mismatch",
        ),
        (
            "CREATE TRIGGER test_resolution AFTER UPDATE OF state ON question_reply_outbox BEGIN UPDATE question_reply_outbox SET reply_text = 'unexpected replacement' WHERE canonical_message_id = NEW.canonical_message_id; END",
            "dead resolution postconditions failed",
        ),
    ];
    for (setup, want) in cases {
        assert_fails_without_changes(setup, want).await;
    }
}
