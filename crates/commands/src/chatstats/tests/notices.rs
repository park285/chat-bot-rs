use std::sync::Arc;
use std::time::Duration;

use chatbot_platform::digest::sha256;
use chatbot_state::storage::statedb::{self, StateDb};
use chatbot_state::testsupport::TempState;
use sqlitedb::rusqlite::{self, Connection, params_from_iter};
use tokio::time::Instant;

use super::support::{message, now_unix};
use crate::chatstats::cursor::NoticeSet;
use crate::chatstats::{Scope, SelectedMessages, SummaryCursors};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn edited() -> NoticeSet {
    let old = ["이전 진행", "이전 빈 대화", "이전 보류"].map(|text| sha256(text.as_bytes()));
    NoticeSet::new(["진행", "비었음", "보류"], Some(old))
}

async fn seed_summary_history(path: &std::path::Path) {
    let db = sqlitedb::Db::open(
        sqlitedb::DbPath::try_from(path).unwrap(),
        statedb::options(),
    )
    .await
    .unwrap();
    db.migrate(&statedb::migrations()[..12]).await.unwrap();
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute(
            "INSERT INTO chat_summary_cursors VALUES ('2','7','',3,1,1),('2','8','',4,1,1)",
            [],
        )?;
        tx.execute(
            "INSERT INTO chat_summary_deliveries VALUES
         ('old','key','1','7','',3,0,NULL,'advance','sending',1),
         ('done','other','2','7','',3,0,NULL,'advance','applied',1),
         ('ack','ack-key','4','8','t',3,0,NULL,'advance','confirmed',1),
         ('no','no-key','5','8','t',3,0,NULL,'advance','rejected',1)",
            [],
        )
    })
    .await
    .unwrap();
    db.close().await.unwrap();
}

async fn notice_import_second(db: &StateDb) -> i64 {
    db.read(|db| {
        db.query_row(
            "SELECT applied_at_ms / 1000 FROM sqlitedb_migrations WHERE version = 13",
            [],
            |row| row.get(0),
        )
        .map_err(sqlitedb::Error::from)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn the_first_upgrade_filters_pre_migration_notices_in_pending_and_completed_rooms() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/state.db");
    seed_summary_history(&path).await;
    let db = Arc::new(statedb::open(path).await.unwrap());
    let imported_at = notice_import_second(&db).await;
    let cursors = SummaryCursors::new(Arc::clone(&db));
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute(
            "INSERT INTO chat_summary_cursors VALUES ('3','7','',9,2,1)",
            [],
        )
    })
    .await
    .unwrap();
    for (room, expected) in [
        ("4", true),
        ("1", true),
        ("2", true),
        ("3", false),
        ("5", false),
    ] {
        let prior = cursors.notices(room, edited(), deadline()).await.unwrap();
        for text in [" 이전 진행 ", "이전 빈 대화", "이전 보류"] {
            assert_eq!(prior.contains(text, imported_at), expected, "room {room}");
            assert!(!prior.contains(text, imported_at + 1));
        }
        assert!(!prior.contains("보류", imported_at));
    }
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute("DELETE FROM chat_summary_deliveries", [])
    })
    .await
    .unwrap();
    assert!(
        cursors
            .notices("4", edited(), deadline())
            .await
            .unwrap()
            .contains("이전 진행", imported_at)
    );
    check_import_expiration(&db, &cursors).await;
    db.close().await.unwrap();
}

async fn check_import_expiration(db: &StateDb, cursors: &SummaryCursors) {
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute(
            "UPDATE sqlitedb_migrations SET applied_at_ms=1 WHERE version=13",
            [],
        )
    })
    .await
    .unwrap();
    assert!(
        !cursors
            .notices("1", edited(), deadline())
            .await
            .unwrap()
            .contains("이전 진행", now_unix() - 1)
    );
    cursors.notices("6", edited(), deadline()).await.unwrap();
    db.read(|db| {
        let left: u32 = db.query_row(
            "SELECT count(*) FROM chat_summary_legacy_rooms",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(left, 0);
        Ok::<_, sqlitedb::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn fresh_duplicate_notices_use_no_writer_and_expiration_is_bounded() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(Arc::clone(&state.db));
    let texts = NoticeSet::new(["같음", "같음", "다름"], None);
    cursors.notices("1", texts, deadline()).await.unwrap();
    let holding = state.hold_writer().await;
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        cursors.notices(" 1 ", texts, deadline()),
    )
    .await;
    holding.send(()).unwrap();
    assert!(!result.unwrap().unwrap().contains("같음", now_unix() - 1));
    state
        .exec("UPDATE chat_summary_notices SET expires_at=0", vec![])
        .await
        .unwrap();
    state
        .exec(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<100)
        INSERT INTO chat_summary_notices SELECT randomblob(32),zeroblob(32),0 FROM n",
            vec![],
        )
        .await
        .unwrap();
    let prior = cursors.notices("1", edited(), deadline()).await.unwrap();
    assert!(!prior.contains("같음", now_unix() - 1));
    let count = state
        .db
        .read(|db| {
            Ok::<_, sqlitedb::Error>(db.query_row(
                "SELECT count(*) FROM chat_summary_notices WHERE expires_at=0",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(count, 38);
    state.close().await;
}

#[tokio::test]
async fn a_reset_source_is_independent_of_a_pending_advance() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(Arc::clone(&state.db));
    state.exec("INSERT INTO chat_summary_deliveries VALUES ('old','key','1','7','',4,3,NULL,'advance','sending',1)",vec![]).await.unwrap();
    let scope = Scope::new("1", "7", "");
    for (id, rebase, blocked) in [
        (3, false, true),
        (3, true, false),
        (4, true, true),
        (5, false, false),
    ] {
        let page = SelectedMessages {
            messages: vec![message(id, 7, "대화", now_unix())],
            rebase,
        };
        assert_eq!(
            cursors.sending_range(&scope, 3, &page).await.unwrap(),
            blocked
        );
        assert!(!cursors.sending_range(&scope, 4, &page).await.unwrap());
    }
    state
        .exec(
            "UPDATE chat_summary_deliveries SET operation='rebase'",
            vec![],
        )
        .await
        .unwrap();
    let page = SelectedMessages {
        messages: vec![message(3, 7, "대화", now_unix())],
        rebase: true,
    };
    assert!(cursors.sending_range(&scope, 3, &page).await.unwrap());
    state.close().await;
}

fn explain(db: &Connection, sql: &str) -> rusqlite::Result<String> {
    let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
    let values = params_from_iter(std::iter::repeat_n(1, stmt.parameter_count()));
    stmt.query_map(values, |row| row.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map(|rows| rows.join(" | "))
}

async fn verify_plans(db: &StateDb) {
    db.read(|db| {
        for (sql, index) in [
            (include_str!("../queries/read_notices.sql"), "room_hash=?"),
            (
                include_str!("../queries/prune_notices.sql"),
                "idx_summary_notice_expiration",
            ),
            (include_str!("../queries/legacy_notices.sql"), "room_id=?"),
            (
                include_str!("../queries/sending_range.sql"),
                "idx_summary_sending_range",
            ),
        ] {
            let plan = explain(db, sql)?;
            assert!(plan.contains("SEARCH ") && plan.contains(index), "{plan}");
            if sql.starts_with("DELETE") {
                assert!(plan.contains("USING INTEGER PRIMARY KEY"), "{plan}");
            }
            assert!(
                !plan.contains("SCAN chat_summary") && !plan.contains("USE TEMP B-TREE"),
                "{plan}"
            );
        }
        Ok::<_, sqlitedb::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn summary_notice_queries_use_indexes_before_and_after_analyze() {
    let state = TempState::open().await;
    verify_plans(&state.db).await;
    state
        .exec(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<2048)
        INSERT INTO chat_summary_notices SELECT randomblob(32),zeroblob(32),i FROM n",
            vec![],
        )
        .await
        .unwrap();
    state.exec("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<2048)
        INSERT INTO chat_summary_deliveries SELECT i,i,i,'7','',i,0,NULL,'advance','sending',i FROM n",vec![]).await.unwrap();
    state
        .exec(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<2048)
        INSERT INTO chat_summary_legacy_rooms SELECT i FROM n",
            vec![],
        )
        .await
        .unwrap();
    state.exec("ANALYZE", vec![]).await.unwrap();
    verify_plans(&state.db).await;
    let prune = include_str!("../queries/prune_legacy_rooms.sql");
    assert_eq!(state.exec(prune, vec![0.into()]).await.unwrap(), 0);
    assert_eq!(state.exec(prune, vec![i64::MAX.into()]).await.unwrap(), 64);
    state.close().await;
}
