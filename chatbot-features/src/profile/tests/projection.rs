use std::sync::Arc;
use std::time::SystemTime;

use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::testsupport::TempState;
use sqlitedb::rusqlite::types::Value as SqlValue;

use super::super::projection::{
    HISTORY_PER_USER, NEGATIVE_QUERY_MAX_CHARS, NEGATIVE_QUERY_ROOM_CAP, STATUS_FRESH,
};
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

#[tokio::test]
async fn projected_history_is_capped_per_user() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let cap = usize::try_from(HISTORY_PER_USER).expect("history cap fits");
    let history = (0..cap + 10)
        .map(|index| HistoryEntry {
            old_nickname: "alice".to_owned(),
            new_nickname: format!("nick-{index:03}"),
            timestamp: 1000 + i64::try_from(index).expect("index fits"),
        })
        .collect();
    let snapshot = SearchSnapshot {
        complete: true,
        durable_head: 900,
        query: "alice".to_owned(),
        matches: vec![NicknameMatch {
            user_id: "7".to_owned(),
            nickname: String::new(),
            history,
        }],
    };
    projection
        .write_through(ROOM, snapshot)
        .await
        .expect("write-through");
    let found = projection.lookup(ROOM, "alice").await.expect("lookup");
    let found = found.expect("projection hit");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].history.len(), cap);
    drop(projection);
    state.close().await;
}

const SEED_STATE: &str = "INSERT INTO nickname_projection_sync_state (room_id, as_of_source_log_id, iris_head_source_log_id, complete, built_at, expires_at, status) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
const HOUR_MS: i64 = 3_600_000;

struct SyncRow {
    room: &'static str,
    as_of: i64,
    head: i64,
    complete: bool,
    status: &'static str,
    expires_in_ms: i64,
}

impl SyncRow {
    const fn valid(room: &'static str) -> Self {
        Self {
            room,
            as_of: 100,
            head: 100,
            complete: true,
            status: STATUS_FRESH,
            expires_in_ms: HOUR_MS,
        }
    }

    async fn insert(&self, state: &TempState) {
        let now = unix_ms(SystemTime::now());
        let args = vec![
            SqlValue::Text(self.room.to_owned()),
            SqlValue::Integer(self.as_of),
            SqlValue::Integer(self.head),
            SqlValue::Integer(i64::from(self.complete)),
            SqlValue::Integer(now),
            SqlValue::Integer(now + self.expires_in_ms),
            SqlValue::Text(self.status.to_owned()),
        ];
        state.exec(SEED_STATE, args).await.expect("seed sync state");
    }
}

#[tokio::test]
async fn lookup_is_served_only_by_a_complete_fresh_unexpired_current_state() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let seeded = [
        (
            SyncRow {
                complete: false,
                ..SyncRow::valid("incomplete")
            },
            false,
        ),
        (
            SyncRow {
                expires_in_ms: -HOUR_MS,
                ..SyncRow::valid("expired")
            },
            false,
        ),
        (
            SyncRow {
                as_of: 90,
                ..SyncRow::valid("behind")
            },
            false,
        ),
        (
            SyncRow {
                status: "stale",
                ..SyncRow::valid("stale")
            },
            false,
        ),
        (SyncRow::valid("valid"), true),
    ];
    for (row, valid) in &seeded {
        row.insert(&state).await;
        let found = projection.lookup(row.room, "어떤닉").await.expect("lookup");
        assert_eq!(found, valid.then(Vec::new), "{}", row.room);
    }
    let missing = projection
        .lookup("missing", "어떤닉")
        .await
        .expect("lookup");
    assert_eq!(missing, None);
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
async fn advance_head_alone_never_makes_the_projection_valid() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    projection.advance_head(ROOM, 50).await.expect("advance");
    assert_eq!(sync_flags(&state).await, (false, "stale".to_owned()));
    let found = projection.lookup(ROOM, "anything").await.expect("lookup");
    assert_eq!(found, None);
    drop(projection);
    state.close().await;
}

#[tokio::test]
async fn advance_head_invalidates_a_valid_projection_but_keeps_it_complete() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let written = projection
        .write_through(
            ROOM,
            snapshot(100, "과거닉", vec![changed("123", "과거닉", "현재닉")]),
        )
        .await;
    written.expect("write-through");
    let before = projection.lookup(ROOM, "과거닉").await.expect("lookup");
    assert_eq!(before.map(|found| found.len()), Some(1));
    projection.advance_head(ROOM, 200).await.expect("advance");
    let after = projection.lookup(ROOM, "과거닉").await.expect("lookup");
    assert_eq!(after, None);
    assert_eq!(sync_flags(&state).await, (true, STATUS_FRESH.to_owned()));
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
