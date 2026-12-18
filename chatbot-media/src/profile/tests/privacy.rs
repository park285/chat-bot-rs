use std::sync::Arc;

use chatbot_state::testsupport::TempState;
use iris_client::{
    NicknameHistoryEntry, NicknameHistorySearchMatch, NicknameHistorySearchResponse,
};

use super::super::{IrisLookup, Lookup, Member, NicknameProjection, log_ref};
use super::{Canned, Directory, Logs, Media, ROOM, controller, guard};
use chatbot_features::types::{IncomingMentionTarget, MessageContext};

const CANARY_NICKNAME: &str = "카나리닉네임";
const CANARY_USER_ID: &str = "8691114094424718810";
const CANARY_CHAT_LOG_ID: &str = "4611686018427387904";
const PREVIOUS_NICKNAME: &str = "카푸치노";
const PROJECTION_TABLES: [&str; 3] = [
    "nickname_projection_events",
    "nickname_projection_negative_queries",
    "nickname_projection_sync_state",
];

fn mentioning_canary() -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        user_id: "requester-1".to_owned(),
        chat_log_id: CANARY_CHAT_LOG_ID.to_owned(),
        mentions: vec![IncomingMentionTarget {
            user_id: CANARY_USER_ID.to_owned(),
            nickname: CANARY_NICKNAME.to_owned(),
            at: vec![0],
            len: 6,
        }],
        ..MessageContext::default()
    }
}

fn canary_prompt() -> String {
    format!("@{CANARY_NICKNAME}")
}

fn member(user_id: &str, nickname: &str) -> Canned {
    Canned {
        members: vec![Member {
            user_id: user_id.to_owned(),
            nickname: nickname.to_owned(),
        }],
        image_url: None,
    }
}

#[tokio::test]
async fn nick_search_failure_logs_no_query() {
    let (logs, _capture) = Logs::capture();
    let controller = controller(Media::Bytes(1), member("111", "현재닉"));
    let meta = MessageContext {
        room_id: ROOM.to_owned(),
        user_id: CANARY_USER_ID.to_owned(),
        ..MessageContext::default()
    };
    controller.nick_search(&meta, CANARY_NICKNAME).await;
    assert_eq!(logs.messages(), ["nick_search_lookup_failed"]);
    assert_eq!(
        logs.field("nick_search_lookup_failed", "user_id"),
        log_ref(CANARY_USER_ID)
    );
    logs.assert_absent(&[CANARY_NICKNAME, CANARY_USER_ID]);
    assert_eq!(controller.runtime.replies(), ["nicksearch lookup failed"]);
}

#[tokio::test]
async fn who_history_failure_logs_no_target_nickname_or_user_id() {
    let (logs, _capture) = Logs::capture();
    let controller = controller(Media::Bytes(1), member(CANARY_USER_ID, CANARY_NICKNAME));
    controller.who(&mentioning_canary(), &canary_prompt()).await;
    let event = "who_nickname_history_lookup_failed";
    assert_eq!(logs.messages(), [event]);
    assert_eq!(logs.field(event, "chat_log_id"), CANARY_CHAT_LOG_ID);
    assert_eq!(logs.field(event, "stage"), "history");
    logs.assert_absent(&[CANARY_NICKNAME, CANARY_USER_ID]);
    assert_eq!(controller.runtime.replies(), ["who lookup failed"]);
}

#[tokio::test]
async fn profile_lookup_failure_logs_no_target_user_id() {
    let (logs, _capture) = Logs::capture();
    let controller = controller(Media::Bytes(1), Canned::default());
    controller
        .profile(&mentioning_canary(), &canary_prompt())
        .await;
    assert_eq!(logs.messages(), ["profile_lookup_failed"]);
    assert_eq!(
        logs.field("profile_lookup_failed", "user_id"),
        log_ref("requester-1")
    );
    logs.assert_absent(&[CANARY_NICKNAME, CANARY_USER_ID]);
    assert_eq!(controller.runtime.replies(), ["profile lookup failed"]);
}

fn canary_search() -> NicknameHistorySearchResponse {
    let mut entry = NicknameHistoryEntry::default();
    entry.previous_display_name = PREVIOUS_NICKNAME.to_owned();
    entry.current_display_name = CANARY_NICKNAME.to_owned();
    entry.source_log_id = 7;
    entry.created_at_ms = 1_778_226_335_000;
    let mut found = NicknameHistorySearchMatch::default();
    found.user_id = CANARY_USER_ID.parse().expect("canary user id");
    found.latest_nickname = CANARY_NICKNAME.to_owned();
    found.history = vec![entry];
    let mut search = NicknameHistorySearchResponse::default();
    search.complete = true;
    search.durable_head_source_log_id = 7;
    search.matches = vec![found];
    search
}

#[tokio::test]
async fn projection_lookup_and_write_paths_log_no_names_or_user_ids() {
    let (logs, _capture) = Logs::capture();
    let state = TempState::open().await;
    let directory = Directory {
        search: canary_search(),
        ..Directory::default()
    };
    let requests = Arc::clone(&directory.requests);
    let projection = NicknameProjection::new(Arc::clone(&state.db));
    let lookup = IrisLookup::with_projection(directory, projection);
    let fetched = lookup.search_nickname_exact(ROOM, CANARY_NICKNAME).await;
    let projected = lookup.search_nickname_exact(ROOM, CANARY_NICKNAME).await;
    let fetched = fetched.expect("iris search");
    assert_eq!(projected.expect("projected search"), fetched);
    assert_eq!(guard(&requests).len(), 1);
    for table in PROJECTION_TABLES {
        let drop_table = format!("DROP TABLE {table}");
        state
            .exec(&drop_table, Vec::new())
            .await
            .expect("drop table");
    }
    let degraded = lookup.search_nickname_exact(ROOM, PREVIOUS_NICKNAME).await;
    assert_eq!(degraded.expect("degraded search"), fetched);
    assert_eq!(
        logs.messages(),
        [
            "nickname_projection_lookup_failed",
            "nickname_projection_negative_lookup_failed",
            "nickname_projection_write_through_failed",
        ]
    );
    logs.assert_absent(&[CANARY_NICKNAME, PREVIOUS_NICKNAME, CANARY_USER_ID]);
    drop(lookup);
    state.close().await;
}
