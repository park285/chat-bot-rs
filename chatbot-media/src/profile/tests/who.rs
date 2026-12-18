use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chatbot_session::messages::Catalog;
use iris_client::MemberInfo;

use super::super::{Controller, IrisLookup, Roster};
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

async fn who_replies(refuses: bool) -> Vec<String> {
    let directory = Directory {
        members: vec![member(5, "가나"), member(6, "다라")],
        ..Directory::default()
    };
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
        mentions: vec![target("5", "가나", 0), target("6", "다라", 4)],
        ..MessageContext::default()
    };
    controller.who(&meta, "@가나 @다라").await;
    controller.runtime.replies()
}

const FIRST: &str = "닉네임 변경 이력 (1/2)\n대상: 가나\n총 0건 · 최신순\n\n변경 이력이 없습니다.";
const SECOND: &str = "닉네임 변경 이력 (2/2)\n대상: 다라\n총 0건 · 최신순\n\n변경 이력이 없습니다.";

#[tokio::test]
async fn who_sends_one_history_message_per_mentioned_member() {
    assert_eq!(who_replies(false).await, [FIRST, SECOND]);
}

#[tokio::test]
async fn who_stops_after_a_refused_history_message() {
    assert_eq!(who_replies(true).await, [FIRST]);
}
