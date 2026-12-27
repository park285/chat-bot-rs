use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{self, StatementStatus, params};

use super::{Fixture, HOUR, MEMORY_DELETE, MINUTE, SESSION_RESET, actions, event};
use crate::audit::{Event, LIST_CHUNK_SIZE, ListOptions, PRUNE_SQL};

#[tokio::test]
async fn listing_hides_entries_outside_the_retention_window() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, HOUR);
    fixture
        .append(&log, event(SESSION_RESET), fixture.now - 2 * HOUR)
        .await;
    fixture
        .append(&log, event(MEMORY_DELETE), fixture.now - 30 * MINUTE)
        .await;
    let page = fixture
        .list(
            &log,
            ListOptions {
                limit: 10,
                ..ListOptions::default()
            },
        )
        .await;
    assert_eq!(actions(&page), [MEMORY_DELETE]);
    assert_eq!((page.has_more, page.total_count), (false, 1));
    fixture.close().await;
}

#[tokio::test]
async fn append_prunes_entries_that_expired_while_idle() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, HOUR);
    for age in [2 * HOUR, 90 * MINUTE] {
        fixture
            .append(&log, event(SESSION_RESET), fixture.now - age)
            .await;
    }
    assert_eq!(fixture.raw_count().await, 2);
    fixture
        .append(&log, event(MEMORY_DELETE), fixture.now)
        .await;
    assert_eq!(fixture.raw_count().await, 1);
    fixture.close().await;
}

#[tokio::test]
async fn listing_never_prunes_and_append_prunes_across_chunks() {
    let fixture = Fixture::open().await;
    let unbounded = fixture.log(2 * LIST_CHUNK_SIZE as u64 + 16, Duration::ZERO);
    fixture
        .append(&unbounded, event(MEMORY_DELETE), fixture.now - 30 * MINUTE)
        .await;
    let expired = LIST_CHUNK_SIZE + 6;
    for index in 0..expired {
        let entry = Event {
            user_id: format!("expired-user-{index:02}"),
            ..event(SESSION_RESET)
        };
        fixture
            .append(&unbounded, entry, fixture.now - 2 * HOUR)
            .await;
    }
    let retained = fixture.log(2 * LIST_CHUNK_SIZE as u64 + 16, HOUR);
    let page = fixture
        .list(
            &retained,
            ListOptions {
                limit: 10,
                ..ListOptions::default()
            },
        )
        .await;
    assert_eq!(page.total_count, 1);
    let raw = i64::try_from(expired + 1).expect("small count");
    assert_eq!(fixture.raw_count().await, raw);
    fixture
        .append(&retained, event(SESSION_RESET), fixture.now)
        .await;
    assert_eq!(fixture.raw_count().await, 2);
    fixture.close().await;
}

#[tokio::test]
async fn idle_retention_prunes_in_bounded_batches() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, HOUR);
    let appended_at = SystemTime::now() - 2 * HOUR;
    for _ in 0..3 {
        fixture.append(&log, event("expired"), appended_at).await;
    }
    let page = log
        .list(ListOptions::default())
        .await
        .expect("list after restart");
    assert_eq!(page.total_count, 0);
    let mut pruned = Vec::new();
    for _ in 0..3 {
        let log = log.clone();
        let count = fixture
            .state
            .db
            .write(WriteOptions::default(), move |tx| log.prune_expired(tx, 2))
            .await
            .expect("prune audit entries");
        pruned.push(count);
    }
    assert_eq!(pruned, [2, 1, 0]);
    let unchanged = fixture
        .state
        .db
        .write(WriteOptions::default(), move |tx| log.prune_expired(tx, 0))
        .await
        .expect("zero batch");
    assert_eq!(unchanged, 0);
    fixture.close().await;
}

#[tokio::test]
async fn pruning_keeps_id_order_and_counts_overlapping_expirations_once() {
    let fixture = Fixture::open().await;
    fixture
        .state
        .db
        .write(WriteOptions::default(), |tx| {
            tx.execute(
                "INSERT INTO chatbot_admin_audit (id, created_utc, payload, expires_at) VALUES
                 (1, '2026-03-02', x'00', 100),
                 (2, '2026-03-04', x'00', 100),
                 (3, '2026-03-01', x'00', NULL),
                 (4, '2026-03-01', x'00', 99),
                 (5, '2026-03-03', x'00', NULL),
                 (6, '2026-03-04', x'00', 101)",
                [],
            )?;
            for (limit, deleted, remaining) in [(2, 2, "3,4,5,6"), (4, 2, "5,6")] {
                assert_eq!(
                    tx.execute(PRUNE_SQL, params!["2026-03-03", limit, 100])?,
                    deleted
                );
                let ids: String = tx.query_row(
                    "SELECT group_concat(id ORDER BY id) FROM chatbot_admin_audit",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(ids, remaining);
            }
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .expect("prune overlapping expirations");
    fixture.close().await;
}

#[tokio::test]
async fn pruning_avoids_walking_the_table_for_sparse_and_dense_expirations() {
    let fixture = Fixture::open().await;
    fixture
        .state
        .db
        .write(WriteOptions::default(), |tx| {
            tx.execute(
                "WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id<4096)
                 INSERT INTO chatbot_admin_audit (id, created_utc, payload, expires_at)
                 SELECT id, iif(id BETWEEN 4089 AND 4095, '2026-03-01', '2026-03-03'), x'00',
                        iif(id>=4090, 100, NULL) FROM ids",
                [],
            )?;
            for (cutoff, now, deleted) in [
                ("2026-03-01", 99, 0),
                ("2026-03-03", 100, 8),
                ("2026-03-04", 100, 8),
            ] {
                let mut statement = tx.prepare(PRUNE_SQL)?;
                assert_eq!(statement.execute(params![cutoff, 8, now])?, deleted);
                let steps = statement.get_status(StatementStatus::VmStep);
                assert!((1..4096).contains(&steps), "cutoff={cutoff}, steps={steps}");
            }
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .expect("check audit pruning work");
    fixture.close().await;
}
