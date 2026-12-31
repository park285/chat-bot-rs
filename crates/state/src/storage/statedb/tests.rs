use std::assert_matches;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sqlitedb::rusqlite::types::Value;
use tokio::sync::oneshot;

use super::{OriginError, is_constraint, is_trigger_rejection, is_unique, migrations};
use crate::testsupport::{TempState, text};

#[test]
fn migration_list_matches_the_migrations_directory() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/storage/statedb/migrations");
    let on_disk: BTreeSet<String> = std::fs::read_dir(&directory)
        .expect("read migrations directory")
        .map(|entry| {
            entry
                .expect("read migrations entry")
                .file_name()
                .into_string()
                .expect("migration names are UTF-8")
        })
        .collect();
    let listed: Vec<String> = migrations()
        .into_iter()
        .map(|migration| migration.name.into_owned())
        .collect();
    assert_eq!(listed.iter().cloned().collect::<BTreeSet<_>>(), on_disk);
    for migration in migrations() {
        let bytes = std::fs::read(directory.join(migration.name.as_ref())).expect("read migration");
        assert_eq!(migration.sql.as_bytes(), bytes, "{}", migration.name);
    }
}

#[tokio::test]
async fn origin_is_required_and_sealed() {
    let state = TempState::open().await;
    assert_matches!(
        super::read_origin(&state.db).await,
        Err(OriginError::Missing)
    );
    super::record_fresh_origin(&state.db)
        .await
        .expect("record fresh origin");
    let origin = super::read_origin(&state.db).await.expect("read origin");
    assert_eq!(origin.disposition, "fresh");
    assert_eq!(origin.source_target_id, None);
    match super::record_fresh_origin(&state.db).await {
        Err(sqlitedb::WriteError::Aborted(error)) => assert!(is_unique(&error), "{error}"),
        other => panic!("a second origin = {other:?}, want a unique violation"),
    }
    for statement in [
        "UPDATE chatbot_state_origin SET disposition = 'fresh'",
        "DELETE FROM chatbot_state_origin",
    ] {
        let error = state.exec(statement, vec![]).await.expect_err(statement);
        assert!(is_constraint(&error), "{statement}: {error}");
    }
    state.close().await;
}

#[tokio::test]
async fn numeric_identifier_checks_reject_invalid_ids() {
    let state = TempState::open().await;
    let insert = "INSERT INTO mention_digest_claims (id, room_id, target_user_id, return_message_id, reply_thread_id, returned_at, created_at, updated_at) VALUES (?1, ?2, 'user', '1', '1', 0, 0, 0)";
    let digest = |c: char| c.to_string().repeat(64);
    let cases = [
        (digest('a'), "1", true),
        (digest('b'), "9007199254740993", true),
        (digest('c'), "0", false),
        (digest('d'), "01", false),
        (digest('e'), "", false),
        (digest('f'), "1a", false),
        (digest('0'), "-1", false),
        (digest('1'), "1 ", false),
        (digest('A'), "2", false),
        (digest('a')[..63].to_owned(), "3", false),
        (digest('a') + "0", "4", false),
        (digest('g'), "5", false),
    ];
    for (id, room, ok) in cases {
        let result = state.exec(insert, vec![text(&id), text(room)]).await;
        match result {
            Ok(_) => assert!(ok, "id {id:?} room {room:?} accepted"),
            Err(error) => assert!(
                !ok && is_constraint(&error),
                "id {id:?} room {room:?}: {error}"
            ),
        }
    }
    state.close().await;
}

#[tokio::test]
async fn date_columns_reject_non_calendar_text() {
    let state = TempState::open().await;
    for (date, ok) in [
        ("2026-11-27", true),
        ("2026-02-29", false),
        ("2026-1-27", false),
        ("2026-11-27 00:00:00", false),
        ("", false),
    ] {
        let result = state
            .exec(
                "INSERT INTO image_quota_usage (user_id, used_date) VALUES (?1, ?2)",
                vec![text(&format!("user-{date}")), text(date)],
            )
            .await;
        match result {
            Ok(_) => assert!(ok, "{date:?} accepted"),
            Err(error) => assert!(!ok && is_constraint(&error), "{date:?}: {error}"),
        }
    }
    state.close().await;
}

#[tokio::test]
async fn session_metadata_thread_guard() {
    let state = TempState::open().await;
    let insert = "INSERT INTO session_metadata (session_id, room_id, user_id, thread_id, seq, created_at, updated_at) VALUES (?1, 'room', 'user', ?2, ?3, 0, 0)";
    state
        .exec(insert, vec![text("s1"), text("thread"), Value::Integer(1)])
        .await
        .expect("first session");
    let error = state
        .exec(insert, vec![text("s2"), text("thread"), Value::Integer(2)])
        .await
        .expect_err("a second session on the same thread");
    assert!(is_trigger_rejection(&error, "PTB01"), "{error}");
    assert!(!is_trigger_rejection(&error, "PTB0"), "{error}");
    let error = state
        .exec(
            "UPDATE session_metadata SET thread_id = thread_id WHERE session_id = 's1'",
            vec![],
        )
        .await
        .expect_err("thread update");
    assert!(is_constraint(&error), "{error}");
    assert!(!is_trigger_rejection(&error, "PTB01"), "{error}");
    state.close().await;
}

#[tokio::test]
async fn inbox_resolution_requires_manual_review() {
    let state = TempState::open().await;
    state
        .exec(
            "INSERT INTO iris_webhook_inbox (scope, message_id, ordering_key, payload, available_at, created_at, updated_at) VALUES ('chatbotrs', 'm1', 'room', '{\"k\":1}', 0, 0, 0)",
            vec![],
        )
        .await
        .expect("admit");
    let resolve = "INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, resolved_at, resolved_by, resolution_disposition) VALUES (1, 1, ?1, 'closed_without_replay')";
    let error = state
        .exec(resolve, vec![text("operator")])
        .await
        .expect_err("resolution of a pending row");
    assert!(is_constraint(&error), "{error}");
    state
        .exec(
            "UPDATE iris_webhook_inbox SET status = 'manual_review', payload = '{}', terminal_at = 1, terminal_reason = 'dead' WHERE id = 1",
            vec![],
        )
        .await
        .expect("manual review");
    let error = state
        .exec(resolve, vec![text(" operator")])
        .await
        .expect_err("untrimmed resolver");
    assert!(is_constraint(&error), "{error}");
    state
        .exec(resolve, vec![text("operator")])
        .await
        .expect("resolution");
    let error = state
        .exec(
            "UPDATE iris_webhook_inbox SET status = 'pending', terminal_at = NULL, terminal_reason = NULL WHERE id = 1",
            vec![],
        )
        .await
        .expect_err("reopening a resolved row");
    assert!(is_constraint(&error), "{error}");
    state.close().await;
}

#[tokio::test]
async fn close_waits_for_reads_whose_callers_stopped_waiting() {
    const PENDING: Duration = Duration::from_millis(100);
    let state = TempState::open().await;
    state
        .exec("CREATE TABLE close_probe (v INTEGER) STRICT", vec![])
        .await
        .expect("create probe table");
    state
        .exec("INSERT INTO close_probe VALUES (1)", vec![])
        .await
        .expect("seed probe table");
    let (entered, started) = oneshot::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let db = Arc::clone(&state.db);
    let reader = tokio::spawn(async move {
        db.read(move |connection| {
            let mut statement = connection
                .prepare("SELECT v FROM close_probe")
                .expect("prepare probe read");
            let mut rows = statement.query([]).expect("query probe table");
            rows.next().expect("step probe read");
            entered.send(()).expect("signal the open snapshot");
            held.recv().ok();
            Ok::<_, OriginError>(())
        })
        .await
    });
    started.await.expect("read holds a snapshot");
    state
        .exec("INSERT INTO close_probe VALUES (2)", vec![])
        .await
        .expect("write past the snapshot");
    reader.abort();
    let closing = state.db.close();
    tokio::pin!(closing);
    let waiting = tokio::time::timeout(PENDING, &mut closing).await.is_err();
    drop(release);
    let closed = closing.await;
    assert!(waiting && closed.is_ok(), "{waiting} {closed:?}");
}

async fn seed_legacy_chatbotgo_state(path: &Path) {
    let pre_rename: Vec<_> = migrations()
        .into_iter()
        .take_while(|migration| migration.name != "0003_rename_scope_chatbotrs.sql")
        .collect();
    assert_eq!(pre_rename.len(), 2);

    let db_path = sqlitedb::DbPath::try_from(path).expect("valid db path");
    let db = sqlitedb::Db::open(db_path, super::options())
        .await
        .expect("open pre-rename database");
    db.migrate(&pre_rename)
        .await
        .expect("apply baseline and 0002 migrations");
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute_batch(
            "INSERT INTO iris_webhook_inbox (id, scope, message_id, ordering_key, payload, status, attempts, available_at, created_at, updated_at)
             VALUES (1, 'chatbotgo', 'm-pending', 'room-1', '{\"k\":1}', 'pending', 0, 10, 10, 10);
             INSERT INTO iris_webhook_inbox (id, scope, message_id, ordering_key, payload, status, attempts, available_at, claim_token, lease_until, created_at, updated_at)
             VALUES (2, 'chatbotgo', 'm-proc', 'room-2', '{\"k\":2}', 'processing', 1, 10, 'tok-1', 99, 10, 10);
             INSERT INTO iris_webhook_inbox (id, scope, message_id, ordering_key, payload, status, attempts, available_at, terminal_at, terminal_reason, created_at, updated_at)
             VALUES (3, 'chatbotgo', 'm-dead', 'room-3', '{}', 'manual_review', 6, 10, 20, 'dead', 10, 20);
             INSERT INTO iris_webhook_inbox (id, scope, message_id, ordering_key, payload, status, attempts, available_at, terminal_at, created_at, updated_at)
             VALUES (4, 'chatbotgo', 'm-temp', 'room-4', '{}', 'completed', 1, 10, 20, 10, 20);
             DELETE FROM iris_webhook_inbox WHERE id = 4;
             INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, last_error, retry_scheduled, resolved_at, resolved_by, resolution_disposition)
             VALUES (3, 'boom', 1, 30, 'operator', 'closed_without_replay');",
        )
    })
    .await
    .expect("seed legacy chatbotgo rows");
    db.close().await.expect("close pre-rename database");
}

async fn inspect_migrated_chatbotrs_state(
    upgraded: &super::StateDb,
) -> (
    Vec<(i64, String, String)>,
    (i64, String, i64, String),
    i64,
    i64,
) {
    upgraded
        .read(|connection| {
            let scopes: Vec<(i64, String, String)> = {
                let mut stmt = connection
                    .prepare("SELECT id, scope, message_id FROM iris_webhook_inbox ORDER BY id")?;
                let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let meta = connection.query_row(
                "SELECT inbox_id, last_error, resolved_at, resolved_by FROM chatbot_webhook_inbox_metadata WHERE inbox_id = 3",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let seq = connection.query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'iris_webhook_inbox'",
                [],
                |row| row.get(0),
            )?;
            let fk_violations = connection.query_row(
                "SELECT count(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            Ok::<_, sqlitedb::Error>((scopes, meta, seq, fk_violations))
        })
        .await
        .expect("inspect upgraded state")
}

#[tokio::test]
async fn migration_0003_renames_inbox_scope_without_data_loss() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("state").join("chatbotrs-state.db");
    seed_legacy_chatbotgo_state(&path).await;

    let db_path = sqlitedb::DbPath::try_from(path).expect("valid db path");
    let db = sqlitedb::Db::open(db_path, super::options())
        .await
        .expect("reopen pre-rename database");
    db.migrate(&migrations())
        .await
        .expect("apply 0003 migration");
    let upgraded = super::StateDb::tracking(db);
    let summary = inspect_migrated_chatbotrs_state(&upgraded).await;
    assert_eq!(
        summary.0,
        vec![
            (1, "chatbotrs".to_owned(), "m-pending".to_owned()),
            (2, "chatbotrs".to_owned(), "m-proc".to_owned()),
            (3, "chatbotrs".to_owned(), "m-dead".to_owned()),
        ]
    );
    assert_eq!(summary.1, (3, "boom".to_owned(), 30, "operator".to_owned()));
    assert_eq!(summary.2, 4);
    assert_eq!(summary.3, 0);

    let legacy_err = upgraded
        .write(sqlitedb::WriteOptions::default(), |tx| {
            tx.execute(
                "INSERT INTO iris_webhook_inbox (scope, message_id, ordering_key, payload, available_at, created_at, updated_at)
                 VALUES ('chatbotgo', 'm-legacy', 'room-5', '{\"k\":5}', 0, 0, 0)",
                [],
            )
        })
        .await
        .expect_err("legacy chatbotgo scope must be rejected");
    assert_matches!(legacy_err, sqlitedb::WriteError::Aborted(ref error) if is_constraint(error));

    let next_id = upgraded
        .write(sqlitedb::WriteOptions::default(), |tx| {
            tx.execute(
                "INSERT INTO iris_webhook_inbox (scope, message_id, ordering_key, payload, available_at, created_at, updated_at)
                 VALUES ('chatbotrs', 'm-new', 'room-5', '{\"k\":5}', 0, 0, 0)",
                [],
            )?;
            Ok::<_, sqlitedb::rusqlite::Error>(tx.last_insert_rowid())
        })
        .await
        .expect("new chatbotrs scope must succeed");
    assert_eq!(next_id, 5);
    upgraded.close().await.expect("close upgraded database");
}

async fn refused_draws(level: usize, setup: &'static str, table: &'static str) {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("state").join("chatbotrs-state.db");
    let db_path = sqlitedb::DbPath::try_from(path.as_path()).expect("valid db path");
    let old = sqlitedb::Db::open(db_path.clone(), super::options())
        .await
        .expect("open old database");
    old.migrate(&migrations()[..level])
        .await
        .expect("apply old migrations");
    old.write(sqlitedb::WriteOptions::default(), move |tx| {
        tx.execute_batch(setup)
    })
    .await
    .expect("store an unconverted draw");
    old.close().await.expect("close old database");

    let failure = super::open(path)
        .await
        .err()
        .expect("unconverted draws must be refused");
    assert!(
        failure.to_string().contains("ChatBotRs 1.0.63"),
        "{failure}"
    );

    let refused = sqlitedb::Db::open(db_path, super::options())
        .await
        .expect("reopen refused database");
    let counts = refused
        .read(move |connection| {
            let count = |table: &str| {
                connection.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get::<_, i64>(0)
                })
            };
            Ok::<_, sqlitedb::Error>((count(table)?, count("sqlitedb_migrations")?))
        })
        .await
        .expect("inspect refused database");
    assert_eq!(counts, (1, i64::try_from(level).expect("small level")));
    refused.close().await.expect("close refused database");
}

#[tokio::test]
async fn draws_stored_before_migration_0004_are_refused_and_kept() {
    refused_draws(
        3,
        "INSERT INTO draw_image_context (scope_id, owner_id, payload, stored_at, valid_until)
         VALUES (zeroblob(32), zeroblob(32), x'01', 0, 1)",
        "draw_image_context",
    )
    .await;
}

#[tokio::test]
async fn an_unfinished_draw_restore_is_refused_and_kept() {
    refused_draws(
        migrations().len(),
        "CREATE TABLE chatbot_draw_context_0004 (payload BLOB NOT NULL) STRICT;
         INSERT INTO chatbot_draw_context_0004 (payload) VALUES (x'01')",
        "chatbot_draw_context_0004",
    )
    .await;
}

async fn assert_emoticon_query_plans(upgraded: &super::StateDb) {
    let queries = [
        (
            "revision",
            "SELECT revision FROM emoticon_packs WHERE name = 'packcon'",
        ),
        (
            "pack",
            "SELECT command, revision, content_sha256 FROM emoticon_packs WHERE name = 'packcon'",
        ),
        (
            "categories",
            "SELECT position, name, aliases_json FROM emoticon_categories WHERE pack_name = 'packcon' ORDER BY position",
        ),
        (
            "items",
            "SELECT position, item_key, category_position, file_path, content_type, blob_sha256 FROM emoticon_items WHERE pack_name = 'packcon' ORDER BY position",
        ),
        (
            "blob",
            "SELECT data FROM emoticon_blobs WHERE sha256 = zeroblob(32)",
        ),
        (
            "orphan",
            "DELETE FROM emoticon_blobs WHERE NOT EXISTS (SELECT 1 FROM emoticon_items WHERE emoticon_items.blob_sha256 = emoticon_blobs.sha256)",
        ),
    ];
    let plans = upgraded
        .read(move |connection| {
            let mut details = Vec::with_capacity(queries.len());
            for (label, sql) in queries {
                let mut stmt = connection.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(3))?;
                details.push((label, rows.collect::<Result<Vec<_>, _>>()?.join(" | ")));
            }
            Ok::<_, sqlitedb::Error>(details)
        })
        .await
        .expect("explain emoticon query plans");
    for (label, plan) in plans {
        assert!(!plan.contains("USE TEMP B-TREE"), "{label}: {plan}");
        let expected = if label == "orphan" {
            "idx_emoticon_items_blob"
        } else {
            "SEARCH "
        };
        assert!(plan.contains(expected), "{label}: {plan}");
    }
}

#[tokio::test]
async fn migration_0005_creates_emoticon_tables_with_indexed_query_plans() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("state").join("chatbotrs-state.db");
    let pre_0005: Vec<_> = migrations()
        .into_iter()
        .take_while(|migration| migration.name != "0005_emoticon_packs.sql")
        .collect();
    assert_eq!(pre_0005.len(), 4);

    let db_path = sqlitedb::DbPath::try_from(path.as_path()).expect("valid db path");
    let db = sqlitedb::Db::open(db_path, super::options())
        .await
        .expect("open pre-0005 database");
    db.migrate(&pre_0005)
        .await
        .expect("apply migrations through 0004");
    db.close().await.expect("close pre-0005 database");

    let upgraded = super::open(path).await.expect("apply 0005 migration");
    assert_emoticon_query_plans(&upgraded).await;
    upgraded.close().await.expect("close upgraded database");
}

async fn seed_pre_0006_outbox(path: &Path) {
    let pre_0006: Vec<_> = migrations()
        .into_iter()
        .take_while(|migration| migration.name != "0006_question_reply_outbox_persona.sql")
        .collect();
    assert_eq!(pre_0006.len(), 5);

    let db_path = sqlitedb::DbPath::try_from(path).expect("valid db path");
    let db = sqlitedb::Db::open(db_path, super::options())
        .await
        .expect("open pre-0006 database");
    db.migrate(&pre_0006)
        .await
        .expect("apply migrations through 0005");
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute_batch(
            "INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, reply_kind, state, created_at)
             VALUES ('legacy-answer', 'user-1', 'room-1', '', 0, 'req-1', 'reply', 'stored', 1, 2, 3, 0, 0, 'model-a', 'answer', 'staged', 10);
             INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, reply_kind, state, created_at)
             VALUES ('legacy-notice', 'user-1', 'room-1', '', 0, 'req-2', 'notice', '', 0, 0, 0, 0, 0, '', 'notice', 'staged', 10);",
        )
    })
    .await
    .expect("seed pre-0006 outbox rows");
    db.close().await.expect("close pre-0006 database");
}

const INSERT_OUTBOX_PERSONA: &str = "INSERT INTO question_reply_outbox (canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text, input_tokens, output_tokens, total_tokens, cached_input_tokens, reasoning_output_tokens, model, reply_kind, state, created_at, persona) VALUES (?1, 'user-1', 'room-1', '', 0, ?2, 'reply', '', 0, 0, 0, 0, 0, '', ?3, 'staged', 10, ?4)";

#[tokio::test]
async fn migration_0006_adds_outbox_persona_column_preserving_existing_rows() {
    let directory = tempfile::tempdir().expect("create temporary directory");
    let path = directory.path().join("state").join("chatbotrs-state.db");
    seed_pre_0006_outbox(&path).await;

    let upgraded = super::open(path).await.expect("apply 0006 migration");
    let preserved: Vec<(String, String)> = upgraded
        .read(|connection| {
            let mut stmt = connection.prepare(
                "SELECT canonical_message_id, persona FROM question_reply_outbox ORDER BY canonical_message_id",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok::<_, sqlitedb::Error>(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .expect("read preserved rows");
    assert_eq!(
        preserved,
        vec![
            ("legacy-answer".to_owned(), String::new()),
            ("legacy-notice".to_owned(), String::new()),
        ]
    );

    for (id, req, kind, persona) in [
        ("bad-space", "req-3", "answer", " miku"),
        ("bad-notice", "req-4", "notice", "miku"),
    ] {
        let error = upgraded
            .write(sqlitedb::WriteOptions::default(), move |tx| {
                tx.execute(INSERT_OUTBOX_PERSONA, [id, req, kind, persona])
            })
            .await
            .expect_err("invalid outbox persona must be rejected");
        assert_matches!(
            &error,
            sqlitedb::WriteError::Aborted(source) if is_constraint(source),
            "{id}: {error}",
        );
    }

    upgraded
        .write(sqlitedb::WriteOptions::default(), |tx| {
            tx.execute(
                INSERT_OUTBOX_PERSONA,
                ["good-answer", "req-5", "answer", "miku"],
            )
        })
        .await
        .expect("valid answer persona accepted");
    let stored: String = upgraded
        .read(|connection| {
            Ok::<_, sqlitedb::Error>(connection.query_row(
                "SELECT persona FROM question_reply_outbox WHERE canonical_message_id = 'good-answer'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .expect("read inserted persona");
    assert_eq!(stored, "miku");
    upgraded.close().await.expect("close upgraded database");
}
