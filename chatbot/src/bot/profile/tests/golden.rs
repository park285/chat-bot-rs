use std::sync::Arc;

use sqlitedb::rusqlite::types::Value as SqlValue;

use crate::bot::profile::{
    HistoryEntry, NicknameMatch, NicknameProjection, ProjectionStore, SearchSnapshot,
    display_nickname, latest_nickname,
};
use crate::tests::support::TempState;

const BLANK_EVENT: &str = "INSERT OR REPLACE INTO nickname_projection_events (room_id, source_log_id, user_id, previous_display_name, current_display_name, created_at_ms) VALUES (?1, ?2, ?3, ' ', '', ?4)";

#[test]
fn profile_display_and_latest_nickname_normalize_history() {
    assert_eq!(display_nickname("  민수  "), "민수");
    assert_eq!(display_nickname("   "), "");
    let history = vec![
        HistoryEntry {
            old_nickname: "중간".to_owned(),
            new_nickname: "최신".to_owned(),
            timestamp: 200,
        },
        HistoryEntry {
            old_nickname: "초기".to_owned(),
            new_nickname: "중간".to_owned(),
            timestamp: 100,
        },
    ];
    assert_eq!(latest_nickname(&history), "최신");
}

#[tokio::test]
async fn blank_newer_projection_row_does_not_duplicate_user_in_lookup() {
    let state = TempState::open().await;
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    projection
        .write_through(
            "100",
            SearchSnapshot {
                complete: true,
                durable_head: 10,
                query: "알파".to_owned(),
                matches: vec![NicknameMatch {
                    user_id: "u1".to_owned(),
                    nickname: "알파".to_owned(),
                    history: vec![HistoryEntry {
                        old_nickname: "베타".to_owned(),
                        new_nickname: "알파".to_owned(),
                        timestamp: 10,
                    }],
                }],
            },
        )
        .await
        .expect("write_through");
    state
        .exec(
            BLANK_EVENT,
            vec![
                SqlValue::Text("100".to_owned()),
                SqlValue::Integer(20),
                SqlValue::Text("u1".to_owned()),
                SqlValue::Integer(20),
            ],
        )
        .await
        .expect("insert blank event");
    let found = projection
        .lookup("100", "알파")
        .await
        .expect("lookup")
        .expect("hit");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].user_id, "u1");
    drop(projection);
    state.close().await;
}
