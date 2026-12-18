use iris_client::webhook::{Message, MessageJson};

use crate::parse::{execution_lane, ordering_partition_key, webhook_execution_partition};
use chatbot_features::types::{ExecutionLane, ExecutionPartition};

const ROOM: &str = "room-1";
const ASK: &str = "!질문 hello";

fn message(text: &str, user_id: &str, thread_id: Option<&str>) -> Message {
    Message {
        msg: text.to_owned(),
        room: ROOM.to_owned(),
        json: MessageJson {
            user_id: user_id.to_owned(),
            thread_id: thread_id.map(str::to_owned),
            ..MessageJson::default()
        },
        ..Message::default()
    }
}

fn key(text: &str, user_id: &str) -> String {
    webhook_execution_partition(&message(text, user_id, None))
        .paid_work_key()
        .to_string()
}

#[test]
fn draw_work_selects_the_draw_lane() {
    assert_eq!(execution_lane("!그림 고양이"), ExecutionLane::Draw);
    assert_eq!(
        execution_lane("!질문 이미지 생성 바다"),
        ExecutionLane::Draw
    );
    assert_eq!(execution_lane("!그림"), ExecutionLane::Standard);
    assert_eq!(execution_lane(ASK), ExecutionLane::Standard);
}

#[test]
fn users_and_lanes_get_separate_partitions() {
    let a_standard = key(ASK, "user-a");
    let a_draw = key("!그림 고양이", "user-a");

    assert_ne!(a_standard, key(ASK, "user-b"));
    assert_ne!(a_standard, a_draw);
    assert_eq!(a_standard, key("!질문 다시", "user-a"));
    assert_eq!(a_draw, key("!그림 강아지", "user-a"));
    assert_eq!(a_draw, key("!질문 이미지 생성 해질녘 바다", "user-a"));
}

#[test]
fn identified_ordering_key_is_the_paid_work_key() {
    let webhook = message("!그림 고양이", " user-1 ", Some("thread"));
    let partition = webhook_execution_partition(&webhook);
    let paid = ExecutionPartition::resolve("user-1", ROOM, "", ExecutionLane::Draw);

    assert_eq!(
        ordering_partition_key(&webhook).as_deref(),
        Some("user-1\u{1f}draw")
    );
    assert_eq!(partition, paid);
    assert_eq!(
        paid.paid_work_key().to_string(),
        partition.ordering_partition_key()
    );
}

#[test]
fn identity_less_messages_share_a_room_thread_partition_across_lanes() {
    let standard = webhook_execution_partition(&message(ASK, "", Some(" thread-a ")));
    let draw = webhook_execution_partition(&message("!그림 고양이", "", Some(" thread-a ")));
    let other = webhook_execution_partition(&message(ASK, "", Some("thread-b")));

    assert!(standard.is_fallback() && draw.is_fallback());
    assert_eq!(standard.paid_work_key(), draw.paid_work_key());
    assert_ne!(standard.paid_work_key(), other.paid_work_key());
    assert_eq!(
        ordering_partition_key(&message(ASK, "", Some(" thread-a "))).as_deref(),
        Some("room-thread\u{1f}room-1\u{1f}thread-a")
    );
    assert_eq!(
        ordering_partition_key(&message(ASK, " ", None)).as_deref(),
        Some("room-thread\u{1f}room-1")
    );
}
