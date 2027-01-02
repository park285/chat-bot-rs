use chatbot_features::types::{IncomingMentionTarget, MessageContext};
use chatbot_media::profile::{HistoryEntry, log_ref};
use chatbot_state::testsupport::TempState;
use chatbot_state::testsupport::logs::Logs;
use iris_client::{MemberInfo, MemberStats, RoomEventRecord, StatsResponse};

use super::support::{Events, FakeLookup, Parts, locked, meta};
use crate::chatstats::{EVENT_PAGE_LIMIT, MAX_TOTAL_EVENTS, member_stats_request};

const TARGET: &str = "8691114094424718810";
const PROMPT: &str = "@춘식";

fn mention_meta(user_id: &str, nickname: &str) -> MessageContext {
    MessageContext {
        mentions: vec![IncomingMentionTarget {
            user_id: user_id.to_owned(),
            nickname: nickname.to_owned(),
            at: vec![0],
            len: 2,
        }],
        ..meta("123", "1")
    }
}

fn now_ms() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp() * 1000
}

fn text_events(count: usize, created_at_ms: impl Fn(usize) -> i64) -> Vec<RoomEventRecord> {
    (0..count)
        .map(|index| {
            let mut record = RoomEventRecord::default();
            record.id = i64::try_from(index + 1).expect("small id");
            record.user_id = 456;
            record.event_type = "1".to_owned();
            record.payload = r#"{"text":"message"}"#.to_owned();
            record.created_at_ms = created_at_ms(index);
            record
        })
        .collect()
}

fn nickname_member(user_id: i64, nickname: &str) -> MemberInfo {
    let mut info = MemberInfo::default();
    info.user_id = user_id;
    info.nickname = Some(nickname.to_owned());
    info
}

#[tokio::test]
async fn member_nickname_names_the_report_when_the_mention_has_none() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.members = Some(vec![nickname_member(456, "현재닉")]);
    parts.analytics.events = text_events(1, |_| now_ms());
    let controller = parts.build();
    controller
        .handle_chat_stats(&mention_meta("456", ""), PROMPT)
        .await;
    let replies = locked(&controller.runtime.replies).clone();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].failure_log, "send_chat_stats_reply_failed");
    assert!(
        replies[0].text.starts_with("📊 현재닉님의 채팅 통계 📊"),
        "{}",
        replies[0].text
    );
    assert!(
        replies[0].text.contains("  💬 채팅: 1회\n"),
        "{}",
        replies[0].text
    );
}

#[tokio::test]
async fn unresolved_member_nickname_falls_back_to_history() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.members = Some(vec![
        nickname_member(456, "456"),
        nickname_member(456, "user:456"),
    ]);
    parts.history = Some(FakeLookup {
        history: Some(vec![HistoryEntry {
            old_nickname: "예전닉".to_owned(),
            new_nickname: "이력닉".to_owned(),
            timestamp: now_ms(),
        }]),
        ..FakeLookup::default()
    });
    let controller = parts.build();
    controller
        .handle_chat_stats(&mention_meta("456", ""), PROMPT)
        .await;
    let text = controller.runtime.texts().join("");
    assert!(text.starts_with("📊 이력닉님의 채팅 통계"), "{text}");
    assert!(text.contains("• 예전닉\n    ↳ 이력닉 ("), "{text}");
    let limits = locked(&controller.sources.history.as_ref().expect("history").limits).clone();
    assert_eq!(limits, vec![50]);
}

#[tokio::test]
async fn unknown_target_falls_back_to_user_reference() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.members = Some(Vec::new());
    let controller = parts.build();
    controller
        .handle_chat_stats(&mention_meta(" 456 ", ""), PROMPT)
        .await;
    let text = controller.runtime.texts().join("");
    assert!(text.starts_with("📊 user:456님의 채팅 통계"), "{text}");
}

#[tokio::test]
async fn events_beyond_the_cap_mark_the_report_truncated() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    let today = now_ms();
    parts.analytics.events = text_events(MAX_TOTAL_EVENTS + 1, |index| {
        if index == MAX_TOTAL_EVENTS {
            today
        } else {
            today - 86_400_000
        }
    });
    let controller = parts.build();
    let (tally, truncated) = controller.scan_events(123, 456).await.expect("scan");
    assert!(truncated);
    assert_eq!(tally.total.messages, 10_000);
    assert_eq!(tally.today.messages, 1);
    controller
        .handle_chat_stats(&mention_meta("456", "춘식"), PROMPT)
        .await;
    assert!(controller.runtime.texts()[0].contains("※ 최대 10,000건 기준입니다.\n\n"));
}

#[tokio::test]
async fn endless_history_stops_at_the_total_cap() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.mode = Events::Endless;
    let controller = parts.build();
    let (tally, truncated) = controller.scan_events(1, 2).await.expect("scan");
    let pages = locked(&controller.sources.analytics.pages).clone();
    assert!(truncated);
    assert_eq!(tally.total.messages, 0);
    assert_eq!(pages.len(), MAX_TOTAL_EVENTS / EVENT_PAGE_LIMIT + 1);
    assert_eq!(
        pages.last().map(|page| (page.limit, page.before)),
        Some((1, 2))
    );
    assert!(
        pages
            .iter()
            .all(|page| page.chat_id == 1 && page.user_id == 2)
    );
}

#[tokio::test]
async fn oversized_pages_are_cut_to_the_page_limit() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.mode = Events::Oversized;
    let controller = parts.build();
    let (_, truncated) = controller.scan_events(1, 2).await.expect("scan");
    let pages = locked(&controller.sources.analytics.pages).clone();
    assert!(truncated);
    assert_eq!(pages.len(), MAX_TOTAL_EVENTS / EVENT_PAGE_LIMIT + 1);
    assert_eq!(pages[1].before, 1_000_000 - 500);
}

#[tokio::test]
async fn stalled_paging_stops_without_truncation() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.mode = Events::Stalled;
    parts.analytics.events = text_events(EVENT_PAGE_LIMIT, |_| now_ms());
    let controller = parts.build();
    let (tally, truncated) = controller.scan_events(1, 456).await.expect("scan");
    assert_eq!(tally.total.messages, 500);
    assert!(!truncated);
    assert_eq!(locked(&controller.sources.analytics.pages).len(), 2);
}

#[tokio::test]
async fn overlapping_event_pages_count_each_message_once_at_the_cap_and_at_the_end() {
    let state = TempState::open().await;
    for count in [501, 1000, 10_000, 10_001] {
        let mut parts = Parts::new(state.db.clone());
        parts.analytics.events = text_events(count, |_| now_ms());
        parts.analytics.mode = Events::Overlap;
        let controller = parts.build();
        let (tally, truncated) = controller.scan_events(1, 456).await.expect("scan");
        assert_eq!(
            usize::try_from(tally.total.messages).unwrap(),
            count.min(10_000)
        );
        assert_eq!(truncated, count > 10_000);
    }
}

#[tokio::test]
async fn failed_truncation_probe_logs_target_reference_only() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.mode = Events::Endless;
    parts.analytics.probe_fails = true;
    let controller = parts.build();
    let target: i64 = TARGET.parse().expect("target id");
    let (_, truncated) = controller
        .scan_events(1_234_567_890_123_456_789, target)
        .await
        .expect("scan");
    assert!(truncated);
    let line = &logs.lines("chat_stats_truncation_check_failed")[0];
    assert_eq!(line.field("user_id"), log_ref(TARGET));
    assert_eq!(line.field("user_id_role"), "target");
    assert_eq!(line.field("room_id"), "1234567890123456789");
    assert!(line.field("error").contains("iris unavailable"));
    logs.assert_absent(&[TARGET]);
}

#[tokio::test]
async fn failed_member_lookup_logs_target_reference_only() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let controller = Parts::new(state.db.clone()).build();
    controller
        .handle_chat_stats(&mention_meta(TARGET, ""), PROMPT)
        .await;
    let line = &logs.lines("chat_stats_member_lookup_failed")[0];
    assert_eq!(line.field("user_id"), log_ref(TARGET));
    assert_eq!(line.field("user_id_role"), "target");
    assert_eq!(line.field("room"), "123");
    logs.assert_absent(&[TARGET, "userId="]);
    assert!(controller.runtime.texts()[0].starts_with(&format!("📊 user:{TARGET}님의")));
}

#[tokio::test]
async fn failed_history_lookup_renders_without_history() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.history = Some(FakeLookup::default());
    let controller = parts.build();
    controller
        .handle_chat_stats(&mention_meta("456", "춘식"), PROMPT)
        .await;
    assert!(controller.runtime.texts()[0].ends_with("변경 이력이 없습니다."));
    assert_eq!(logs.count("chat_stats_nickname_history_lookup_failed"), 1);
    assert_eq!(
        logs.field("chat_stats_nickname_history_lookup_failed", "user_id"),
        log_ref("456")
    );
}

#[tokio::test]
async fn usage_and_invalid_targets_get_fixed_replies() {
    let state = TempState::open().await;
    let controller = Parts::new(state.db.clone()).build();
    controller
        .handle_chat_stats(&meta("123", "1"), PROMPT)
        .await;
    controller
        .handle_chat_stats(&mention_meta("abc", "춘식"), PROMPT)
        .await;
    controller
        .handle_chat_stats(&mention_meta("18446744073709551615", "춘식"), PROMPT)
        .await;
    controller
        .handle_chat_stats(
            &MessageContext {
                room_id: "room".to_owned(),
                ..mention_meta("456", "춘식")
            },
            PROMPT,
        )
        .await;
    let replies = locked(&controller.runtime.replies).clone();
    let sent = replies
        .iter()
        .map(|reply| (reply.text.as_str(), reply.failure_log))
        .collect::<Vec<_>>();
    assert_eq!(
        sent,
        [
            ("사용법: !채팅 @닉네임", "send_chat_stats_usage_failed"),
            ("사용법: !채팅 @닉네임", "send_chat_stats_usage_failed"),
            (
                "멘션 대상의 userId를 확인할 수 없습니다.",
                "send_chat_stats_invalid_mention_failed"
            ),
        ]
    );
    assert_eq!(
        controller.runtime.failures(),
        ["parse room id: invalid chat id"]
    );
}

#[tokio::test]
async fn failed_event_page_reports_without_the_target_query() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    parts.analytics.mode = Events::Failing;
    let controller = parts.build();
    controller
        .handle_chat_stats(&mention_meta(TARGET, "춘식"), PROMPT)
        .await;
    assert_eq!(
        controller.runtime.failures(),
        [
            "load chat stats: load chat stats room events: get room events before 0: iris http://iris.test/rooms/123/events returned 503"
        ]
    );
    assert_eq!(controller.runtime.texts(), Vec::<String>::new());
}

#[tokio::test]
async fn volume_requests_seven_day_top_ten() {
    let state = TempState::open().await;
    let mut parts = Parts::new(state.db.clone());
    let mut top = MemberStats::default();
    top.user_id = 7;
    top.nickname = Some("춘식".to_owned());
    top.message_count = 3;
    let mut response = StatsResponse::default();
    response.total_messages = 3;
    response.active_members = 1;
    response.top_members = vec![top];
    parts.analytics.stats = response;
    let controller = parts.build();
    controller.handle_chat_volume(&meta(" 123 ", "1")).await;
    controller.handle_chat_volume(&meta("x", "1")).await;
    assert_eq!(
        *locked(&controller.sources.analytics.stats_requests),
        [member_stats_request(123)]
    );
    let replies = locked(&controller.runtime.replies).clone();
    assert_eq!(
        replies[0].text,
        "최근 7일 채팅량 Top 10\n총 3건 · 참여 1명\n\n1. 춘식 - 3건"
    );
    assert_eq!(replies[0].failure_log, "send_chat_volume_reply_failed");
    assert_eq!(
        controller.runtime.failures(),
        ["parse room id: invalid chat id"]
    );
}
