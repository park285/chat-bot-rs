use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;

use super::{Fixture, HOUR, MEMORY_DELETE, MINUTE, SESSION_RESET, actions, event};
use crate::audit::{Event, LIST_CHUNK_SIZE, ListOptions};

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
