use std::sync::Arc;
use std::time::Duration;

use chatbot_state::storage::statedb::{self, StateDb};
use chatbot_state::testsupport::TempState;
use sqlitedb::rusqlite::{self, Connection, params_from_iter};
use tokio::time::Instant;

use super::support::{message, now_unix};
use crate::chatstats::cursor::notices::NoticeSet;
use crate::chatstats::{Scope, SelectedMessages, SummaryCursors};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn edited() -> NoticeSet {
    NoticeSet::new(["진행", "비었음", "보류"])
}

#[tokio::test]
async fn migration_0015_drops_unused_legacy_tables() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private/state.db");
    let db = sqlitedb::Db::open(
        sqlitedb::DbPath::try_from(path.as_path()).unwrap(),
        statedb::options(),
    )
    .await
    .unwrap();
    db.migrate(&statedb::migrations()[..14]).await.unwrap();
    db.write(sqlitedb::WriteOptions::default(), |tx| {
        tx.execute("INSERT INTO chat_summary_legacy_rooms VALUES ('1')", [])?;
        tx.execute(
            "INSERT INTO nickname_projection_events VALUES ('1', 1, 'u', '', 'name', 1)",
            [],
        )
    })
    .await
    .unwrap();
    db.close().await.unwrap();
    let upgraded = statedb::open(path.clone()).await.unwrap();
    let (remaining, fk_violations): (i64, usize) = upgraded
        .read(|db| {
            let remaining = db.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('nickname_projection_events', 'chat_summary_legacy_rooms')",
                [],
                |row| row.get(0),
            )?;
            let mut fk = db.prepare("PRAGMA foreign_key_check")?;
            let fk_violations = fk
                .query_map([], |_| Ok(()))?
                .collect::<Result<Vec<()>, _>>()?
                .len();
            Ok::<_, sqlitedb::Error>((remaining, fk_violations))
        })
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    assert_eq!(fk_violations, 0);
    upgraded.close().await.unwrap();
    let reopened = statedb::open(path).await.unwrap();
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn fresh_duplicate_notices_use_no_writer_and_expiration_is_bounded() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(Arc::clone(&state.db));
    let texts = NoticeSet::new(["같음", "같음", "다름"]);
    cursors.notices("1", texts, deadline()).await.unwrap();
    let holding = state.hold_writer().await;
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        cursors.notices(" 1 ", texts, deadline()),
    )
    .await;
    holding.send(()).unwrap();
    assert!(!result.unwrap().unwrap().contains("같음"));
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
    assert!(!prior.contains("같음"));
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
    state.exec("ANALYZE", vec![]).await.unwrap();
    verify_plans(&state.db).await;
    state.close().await;
}
