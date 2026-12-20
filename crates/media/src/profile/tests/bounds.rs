use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use chatbot_state::testsupport::TempState;
use iris_client::{
    NicknameHistoryEntry, NicknameHistorySearchMatch, NicknameHistorySearchResponse,
    RoomEventRecord,
};
use serde_json::json;
use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use super::super::{
    DEFAULT_HISTORY_LIMIT, IrisLookup, Lookup, MAX_HISTORY_LIMIT, MAX_LOOKUP_ROWS,
    NicknameProjection, PROFILE_MEDIA_LIMIT, PROFILE_MEDIA_TIMEOUT, ProjectionStore, Roster,
};
use super::{Canned, Directory, Media, ROOM, controller, guard};
use chatbot_features::types::{IncomingMentionTarget, MessageContext};

const EXPECTED_EXACT_SEARCH_LIMIT: usize = 50;
const SHARED_NICKNAME: &str = "같은닉";
const SEED_SYNC_STATE: &str = "INSERT INTO nickname_projection_sync_state (room_id, as_of_source_log_id, iris_head_source_log_id, complete, built_at, expires_at, status) VALUES ('100', 1, 1, 1, 0, 9000000000000000, 'fresh')";
const SEED_EVENTS: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) INSERT INTO nickname_projection_events (room_id, source_log_id, user_id, previous_display_name, current_display_name, created_at_ms) SELECT '100', i, 'u' || i, '', '같은닉', i FROM n";

fn nickname_record(user_id: i64, index: i64) -> RoomEventRecord {
    let payload = json!({
        "type": "member_nickname_updated",
        "sourceLogId": index,
        "chatId": 100,
        "userId": user_id,
        "previousDisplayName": format!("old{index}"),
        "currentDisplayName": format!("new{index}"),
        "createdAtMs": 1_700_000_000_000_i64 + index,
    });
    let mut record = RoomEventRecord::default();
    record.event_type = "member_nickname_updated".to_owned();
    record.user_id = user_id;
    record.payload = payload.to_string();
    record
}

#[tokio::test]
async fn nickname_history_never_exceeds_the_history_cap() {
    let directory = Directory {
        records: (1..=1500).map(|index| nickname_record(5, index)).collect(),
        ..Directory::default()
    };
    let requests = Arc::clone(&directory.requests);
    let requested = NonZeroUsize::new(5000).expect("non-zero limit");
    let history = IrisLookup::new(directory)
        .nickname_history(ROOM, "5", requested)
        .await
        .expect("history");
    assert_eq!(history.len(), MAX_HISTORY_LIMIT.get());
    assert_eq!(
        guard(&requests).as_slice(),
        [["events", ROOM, "5", "member_nickname_updated", "1000"]]
    );
}

fn search_match(user_id: i64, entries: i64) -> NicknameHistorySearchMatch {
    let mut found = NicknameHistorySearchMatch::default();
    found.user_id = user_id;
    found.latest_nickname = SHARED_NICKNAME.to_owned();
    found.history = (1..=entries)
        .map(|index| {
            let mut entry = NicknameHistoryEntry::default();
            entry.previous_display_name = format!("old{index}");
            entry.current_display_name = SHARED_NICKNAME.to_owned();
            entry.source_log_id = index;
            entry.created_at_ms = 1_700_000_000_000 + index;
            entry
        })
        .collect();
    found
}

#[tokio::test]
async fn exact_search_keeps_the_match_cap_and_every_history_entry() {
    let matches = (1..=60)
        .map(|user_id| search_match(user_id, if user_id == 1 { 1500 } else { 1 }))
        .collect();
    let mut search = NicknameHistorySearchResponse::default();
    search.complete = true;
    search.durable_head_source_log_id = 2000;
    search.matches = matches;
    let directory = Directory {
        search,
        ..Directory::default()
    };
    let requests = Arc::clone(&directory.requests);
    let found = IrisLookup::new(directory)
        .search_nickname_exact(ROOM, SHARED_NICKNAME)
        .await
        .expect("search");
    assert_eq!(found.len(), EXPECTED_EXACT_SEARCH_LIMIT);
    let longest = found.iter().map(|found| found.history.len()).max();
    assert_eq!(longest, Some(1500));
    assert_eq!(
        guard(&requests).as_slice(),
        [["search", ROOM, SHARED_NICKNAME, "50"]]
    );
}

async fn projection_with_users(users: usize) -> Option<usize> {
    let state = TempState::open().await;
    state
        .exec(SEED_SYNC_STATE, Vec::new())
        .await
        .expect("seed sync state");
    let users = Value::Integer(i64::try_from(users).expect("user count fits"));
    state
        .exec(SEED_EVENTS, vec![users])
        .await
        .expect("seed events");
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let found = projection.lookup(ROOM, SHARED_NICKNAME).await;
    drop(projection);
    state.close().await;
    found.expect("projection lookup").as_ref().map(Vec::len)
}

#[tokio::test]
async fn projection_lookup_gives_up_past_the_row_bound() {
    assert_eq!(
        projection_with_users(MAX_LOOKUP_ROWS).await,
        Some(MAX_LOOKUP_ROWS)
    );
    assert_eq!(projection_with_users(MAX_LOOKUP_ROWS + 1).await, None);
}

fn profile_request() -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        user_id: "requester-1".to_owned(),
        mentions: vec![IncomingMentionTarget {
            user_id: "5".to_owned(),
            nickname: "닉".to_owned(),
            at: vec![0],
            len: 1,
        }],
        ..MessageContext::default()
    }
}

fn with_image() -> Canned {
    Canned {
        image_url: Some("https://example.invalid/profile.png".to_owned()),
        ..Canned::default()
    }
}

#[tokio::test(start_paused = true)]
async fn profile_download_gives_up_at_the_media_timeout() {
    let controller = controller(Media::Hang, with_image());
    let started = Instant::now();
    controller.profile(&profile_request(), "@닉").await;
    let waited = started.elapsed();
    assert!(waited >= PROFILE_MEDIA_TIMEOUT, "{waited:?}");
    assert!(
        waited < PROFILE_MEDIA_TIMEOUT + Duration::from_secs(1),
        "{waited:?}"
    );
    assert_eq!(controller.runtime.replies(), ["profile download failed"]);
    assert_eq!(controller.runtime.images(), 0);
}

#[tokio::test]
async fn profile_download_rejects_media_over_the_byte_limit() {
    let limit = PROFILE_MEDIA_LIMIT.bytes();
    let accepted = controller(Media::Bytes(limit), with_image());
    accepted.profile(&profile_request(), "@닉").await;
    assert_eq!(accepted.runtime.images(), 1);
    assert_eq!(accepted.runtime.replies(), Vec::<String>::new());
    let rejected = controller(Media::Bytes(limit + 1), with_image());
    rejected.profile(&profile_request(), "@닉").await;
    assert_eq!(rejected.runtime.images(), 0);
    assert_eq!(rejected.runtime.replies(), ["profile download failed"]);
}

#[test]
fn history_limits_fall_back_to_the_default_and_stop_at_the_cap() {
    let limits = BTreeMap::from([
        ("room-1/user-1".to_owned(), 0),
        ("room-1/user-2".to_owned(), 1500),
        ("room-1/user-3".to_owned(), 7),
    ]);
    let roster = Roster::from_room_scoped(&BTreeMap::new(), &limits);
    assert_eq!(
        roster.history_limit("room-x", "user-x"),
        DEFAULT_HISTORY_LIMIT
    );
    assert_eq!(roster.history_limit("", ""), DEFAULT_HISTORY_LIMIT);
    assert_eq!(
        roster.history_limit("room-1", "user-1"),
        DEFAULT_HISTORY_LIMIT
    );
    assert_eq!(roster.history_limit("room-1", "user-2"), MAX_HISTORY_LIMIT);
    assert_eq!(roster.history_limit(" room-1 ", " user-3 ").get(), 7);
}

#[test]
fn the_designated_index_reports_rooms_names_and_entries_once_built() {
    use chatbot_state::testsupport::logs::Logs;
    let names: BTreeMap<String, String> = [
        ("81/1", "가 나"),
        ("81/2", "가나"),
        ("81/3", "다"),
        ("90/4", "라"),
        ("/5", "마"),
        ("91/6", " "),
    ]
    .into_iter()
    .map(|(key, name)| (key.to_owned(), name.to_owned()))
    .collect();
    let (logs, guard) = Logs::capture();
    let roster = Roster::from_room_scoped(&names, &BTreeMap::new());
    let empty = Roster::from_room_scoped(&BTreeMap::new(), &BTreeMap::new());
    drop(guard);
    assert_eq!(roster.reverse_lookup("81", "가나"), ["1", "2"]);
    assert_eq!(
        empty.reverse_lookup("81", "가나"),
        Vec::<String>::new().as_slice()
    );
    let built = logs.lines("designated_name_index_built");
    assert_eq!(built.len(), 1);
    assert_eq!(
        (
            built[0].field("rooms"),
            built[0].field("distinct_names"),
            built[0].field("entries")
        ),
        ("2", "3", "4")
    );
}
