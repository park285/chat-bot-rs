use crate::profile::projection::write::NEGATIVE_QUERY_MAX_CHARS;
use crate::profile::projection::write::NEGATIVE_QUERY_ROOM_CAP;
use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::TempState;
use sqlitedb::rusqlite::types::Value as SqlValue;

use super::super::{
    HistoryEntry, NicknameMatch, NicknameProjection, ProjectionError, ProjectionStore,
    SearchSnapshot,
};

const ROOM: &str = "100";

fn negative(query: String) -> SearchSnapshot {
    SearchSnapshot {
        complete: true,
        durable_head: 100,
        query,
        matches: Vec::new(),
    }
}

async fn negative_rows(state: &TempState) -> i64 {
    state
        .db
        .read(|connection| {
            connection
                .query_row(
                    "SELECT count(*) FROM nickname_projection_negative_queries",
                    [],
                    |row| row.get(0),
                )
                .map_err(|error| ProjectionError::Sql("count negative markers", error))
        })
        .await
        .expect("negative marker count")
}

#[tokio::test]
async fn negative_markers_are_bounded_per_room() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let total = NEGATIVE_QUERY_ROOM_CAP + 25;
    for index in 0..total {
        let written = projection
            .write_through(ROOM, negative(format!("없는닉-{index:05}")))
            .await;
        written.expect("negative write-through");
    }
    assert_eq!(negative_rows(&state).await, NEGATIVE_QUERY_ROOM_CAP);
    let newest = format!("없는닉-{:05}", total - 1);
    assert!(
        projection
            .negative_lookup(ROOM, &newest)
            .await
            .expect("newest")
    );
    let oldest = projection.negative_lookup(ROOM, "없는닉-00000").await;
    assert!(!oldest.expect("oldest"));
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn overlong_negative_query_is_not_cached() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let overlong = "가".repeat(NEGATIVE_QUERY_MAX_CHARS + 1);
    let written = projection
        .write_through(ROOM, negative(overlong.clone()))
        .await;
    written.expect("overlong write-through");
    assert_eq!(negative_rows(&state).await, 0);
    assert!(
        !projection
            .negative_lookup(ROOM, &overlong)
            .await
            .expect("overlong")
    );
    let at_limit = "가".repeat(NEGATIVE_QUERY_MAX_CHARS);
    let written = projection
        .write_through(ROOM, negative(at_limit.clone()))
        .await;
    written.expect("at-limit write-through");
    assert_eq!(negative_rows(&state).await, 1);
    assert!(
        projection
            .negative_lookup(ROOM, &at_limit)
            .await
            .expect("at limit")
    );
    drop(projection);
    state.close().await;
}

async fn sync_flags(state: &TempState) -> (bool, String) {
    state
        .db
        .read(|connection| {
            connection
                .query_row(
                    "SELECT complete, status FROM nickname_projection_sync_state WHERE room_id = ?1",
                    [ROOM],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|error| ProjectionError::Sql("read sync state", error))
        })
        .await
        .expect("sync state")
}

fn changed(user_id: &str, old: &str, new: &str) -> NicknameMatch {
    NicknameMatch {
        user_id: user_id.to_owned(),
        nickname: new.to_owned(),
        history: vec![HistoryEntry::new(old, new, 1_778_226_335)],
    }
}

fn snapshot(head: i64, query: &str, matches: Vec<NicknameMatch>) -> SearchSnapshot {
    SearchSnapshot {
        complete: true,
        durable_head: head,
        query: query.to_owned(),
        matches,
    }
}

#[tokio::test]
async fn advance_head_clears_only_its_own_rooms_markers() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    for room in [ROOM, "200"] {
        let written = projection
            .write_through(room, negative("없는닉".to_owned()))
            .await;
        written.expect("negative write-through");
    }
    projection.advance_head(ROOM, 100).await.expect("advance");
    assert_eq!(negative_rows(&state).await, 1);
    let other = projection.negative_lookup("200", "없는닉").await;
    assert!(other.expect("other room"));
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn marker_written_late_by_a_search_older_than_advance_head_is_not_honored() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    projection.advance_head(ROOM, 200).await.expect("advance");
    let late = negative("없는닉".to_owned());
    assert!(late.durable_head < 200);
    let written = projection.write_through(ROOM, late).await;
    written.expect("late negative write-through");
    assert_eq!(negative_rows(&state).await, 1);
    let honored = projection.negative_lookup(ROOM, "없는닉").await;
    assert!(!honored.expect("late marker"));
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn write_through_raises_the_head_without_marking_the_room_complete() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let written = projection
        .write_through(ROOM, negative("없는닉".to_owned()))
        .await;
    written.expect("negative write-through");
    let written = projection
        .write_through(ROOM, snapshot(200, "닉A", vec![changed("1", "닉A", "닉B")]))
        .await;
    written.expect("positive write-through");
    let older = projection.negative_lookup(ROOM, "없는닉").await;
    assert!(!older.expect("older marker"));
    assert_eq!(sync_flags(&state).await, (false, "stale".to_owned()));
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn negative_marker_answers_only_its_own_room_and_query() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let written = projection
        .write_through(ROOM, negative("없는닉".to_owned()))
        .await;
    written.expect("negative write-through");
    for (room, query, marked) in [
        (ROOM, "없는닉", true),
        (ROOM, "검색안한닉", false),
        ("200", "없는닉", false),
    ] {
        let found = projection
            .negative_lookup(room, query)
            .await
            .expect("negative lookup");
        assert_eq!(found, marked, "{room} {query}");
    }
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn positive_write_through_clears_the_negative_marker() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let written = projection
        .write_through(ROOM, negative("닉A".to_owned()))
        .await;
    written.expect("negative write-through");
    assert!(
        projection
            .negative_lookup(ROOM, "닉A")
            .await
            .expect("marked")
    );
    let written = projection
        .write_through(ROOM, snapshot(110, "닉A", vec![changed("1", "닉A", "닉B")]))
        .await;
    written.expect("positive write-through");
    assert!(
        !projection
            .negative_lookup(ROOM, "닉A")
            .await
            .expect("cleared")
    );
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn negative_marker_observed_before_the_head_is_not_honored() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let written = projection
        .write_through(ROOM, negative("없는닉".to_owned()))
        .await;
    written.expect("negative write-through");
    assert!(
        projection
            .negative_lookup(ROOM, "없는닉")
            .await
            .expect("marked")
    );
    let bumped = state
        .exec(
            "UPDATE nickname_projection_sync_state SET iris_head_source_log_id = 200",
            Vec::new(),
        )
        .await;
    bumped.expect("bump head");
    assert!(
        !projection
            .negative_lookup(ROOM, "없는닉")
            .await
            .expect("stale")
    );
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn negative_write_through_purges_expired_markers() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let expired = vec![
        SqlValue::Text(ROOM.to_owned()),
        SqlValue::Text("만료닉".to_owned()),
        SqlValue::Integer(unix_ms(SystemTime::now()) - 1_000),
    ];
    let seeded = state
        .exec(
            "INSERT INTO nickname_projection_negative_queries (room_id, query, expires_at) VALUES (?1, ?2, ?3)",
            expired,
        )
        .await;
    seeded.expect("seed expired marker");
    assert_eq!(negative_rows(&state).await, 1);
    let written = projection
        .write_through(ROOM, negative("새닉".to_owned()))
        .await;
    written.expect("negative write-through");
    assert_eq!(negative_rows(&state).await, 1);
    assert!(
        projection
            .negative_lookup(ROOM, "새닉")
            .await
            .expect("fresh marker")
    );
    drop(projection);
    state.close().await;
}
