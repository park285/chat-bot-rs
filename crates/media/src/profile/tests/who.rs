use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chatbot_session::messages::Catalog;
use iris_client::MemberInfo;

use super::super::{Controller, IrisLookup, Lookup, Roster};
use super::{Directory, Media, ROOM, Replies, TEMPLATES};
use chatbot_features::types::{IncomingMentionTarget, MessageContext};

fn member(user_id: i64, nickname: &str) -> MemberInfo {
    let mut info = MemberInfo::default();
    info.user_id = user_id;
    info.nickname = Some(nickname.to_owned());
    info
}

fn target(user_id: &str, nickname: &str, at: i64) -> IncomingMentionTarget {
    IncomingMentionTarget {
        user_id: user_id.to_owned(),
        nickname: nickname.to_owned(),
        at: vec![at],
        len: 2,
    }
}

async fn who_replies(refuses: bool, fail_user: Option<i64>) -> Vec<String> {
    let directory = Directory {
        members: vec![member(5, "가나"), member(6, "다라")],
        history_pair: Some(tokio::sync::Notify::new()),
        fail_user,
        ..Directory::default()
    };
    lookup_replies(
        directory,
        refuses,
        "@가나 @다라",
        vec![target("5", "가나", 0), target("6", "다라", 4)],
    )
    .await
}

async fn lookup_replies(
    directory: Directory,
    refuses: bool,
    prompt: &str,
    mentions: Vec<IncomingMentionTarget>,
) -> Vec<String> {
    let runtime = Replies {
        media: Media::Bytes(1),
        refuses,
        image_outcome: chatbot_inbox::Outcome::Success,
        sent: Mutex::default(),
    };
    let roster = Roster::new(HashMap::new(), HashMap::new());
    let catalog = Catalog::from_yaml(TEMPLATES).expect("templates");
    let lookup = IrisLookup::new(directory);
    let controller = Controller::new(runtime, Some(lookup), Arc::new(roster), Arc::new(catalog));
    let meta = MessageContext {
        room_id: ROOM.to_owned(),
        user_id: "requester-1".to_owned(),
        mentions,
        ..MessageContext::default()
    };
    tokio::time::timeout(Duration::from_secs(2), controller.who(&meta, prompt))
        .await
        .expect("second history lookup must run while the first waits");
    controller.runtime.replies()
}

const FIRST: &str = "닉네임 변경 이력 (1/2)\n대상: 가나\n총 0건 · 최신순\n\n변경 이력이 없습니다.";
const SECOND: &str = "닉네임 변경 이력 (2/2)\n대상: 다라\n총 0건 · 최신순\n\n변경 이력이 없습니다.";

#[tokio::test]
async fn who_sends_one_history_message_per_mentioned_member() {
    assert_eq!(who_replies(false, None).await, [FIRST, SECOND]);
}

#[tokio::test]
async fn a_failed_second_history_drops_the_waiter_without_sending_partial_results() {
    assert_eq!(who_replies(false, Some(6)).await, ["who lookup failed"]);
}

#[tokio::test]
async fn later_history_failure_discards_previous_results_and_stops_the_next_pair() {
    let directory = Directory {
        members: vec![
            member(5, "가나"),
            member(6, "다라"),
            member(7, "마바"),
            member(8, "사아"),
            member(9, "자차"),
        ],
        fail_user: Some(8),
        ..Directory::default()
    };
    let requests = Arc::clone(&directory.requests);
    let replies = lookup_replies(
        directory,
        false,
        "@가나 @다라 @마바 @사아 @자차",
        vec![
            target("5", "가나", 0),
            target("6", "다라", 4),
            target("7", "마바", 8),
            target("8", "사아", 12),
            target("9", "자차", 16),
        ],
    )
    .await;
    assert_eq!(replies, ["who lookup failed"]);
    let fetched = super::guard(&requests)
        .iter()
        .filter(|request| request[0] == "events")
        .map(|request| request[2].clone())
        .collect::<Vec<_>>();
    assert_eq!(fetched, ["5", "6", "7", "8"]);
}

#[tokio::test]
async fn member_filter_keeps_canonical_ids_in_roster_order() {
    let directory = Directory {
        members: vec![member(5, "가나"), member(7, "제외"), member(6, "다라")],
        ..Directory::default()
    };
    let found = IrisLookup::new(directory)
        .members_by_user_id(ROOM, &[" 6 ".into(), "+7".into(), "07".into(), "5".into()])
        .await
        .expect("members");
    assert_eq!(
        found
            .iter()
            .map(|item| item.user_id.as_str())
            .collect::<Vec<_>>(),
        ["5", "6"]
    );
}

#[tokio::test]
async fn who_stops_after_a_refused_history_message() {
    assert_eq!(who_replies(true, None).await, [FIRST]);
}
