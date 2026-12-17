use chatbot_features::profile::HistoryEntry;
use chatbot_platform::plaintext::display_name;
use iris_client::{MemberStats, StatsResponse};

use crate::chatstats::display::{display_or, without_queries};
use crate::chatstats::{
    ChatStatsReport, PeriodCounters, Tally, bar, grouped, history_timestamp, render_chat_stats,
    render_summary_reply, render_volume, summary_text,
};

const BIDI: &str = "\u{202e}";

fn has_bidi_control(text: &str) -> bool {
    text.chars().any(|letter| {
        matches!(letter, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

fn entry(old: &str, new: &str, timestamp: i64) -> HistoryEntry {
    HistoryEntry {
        old_nickname: old.to_owned(),
        new_nickname: new.to_owned(),
        timestamp,
    }
}

fn member(user_id: i64, nickname: Option<&str>, message_count: i64) -> MemberStats {
    let mut stats = MemberStats::default();
    stats.user_id = user_id;
    stats.nickname = nickname.map(str::to_owned);
    stats.message_count = message_count;
    stats
}

#[test]
fn renderers_strip_bidi_controls_and_use_fallbacks() {
    let stats = render_chat_stats(&ChatStatsReport {
        nickname: BIDI.to_owned(),
        history: vec![entry(BIDI, &format!("새{BIDI}닉"), 1)],
        ..ChatStatsReport::default()
    });
    let named = format!("이{BIDI}름");
    let mut volume_response = StatsResponse::default();
    volume_response.top_members = vec![member(7, Some(&named), 1)];
    let volume = render_volume(&volume_response);
    let mut fallback_response = StatsResponse::default();
    fallback_response.top_members = vec![member(8, Some(BIDI), 1)];
    let fallback = render_volume(&fallback_response);
    for rendered in [&stats, &volume, &fallback] {
        assert!(!has_bidi_control(rendered), "{rendered:?}");
    }
    assert!(stats.contains("알 수 없는 사용자님의"), "{stats}");
    assert!(
        stats.contains("(이전 없음)") && stats.contains("새닉"),
        "{stats}"
    );
    assert!(volume.contains("1. 이름 - 1건"), "{volume}");
    assert!(fallback.contains("1. user:8 - 1건"), "{fallback}");
}

#[test]
fn chat_stats_layout_matches_the_reply_template() {
    let mut hourly = [0; 24];
    hourly[3] = 2;
    hourly[4] = 1;
    hourly[13] = 4;
    let tally = Tally {
        today: PeriodCounters {
            messages: 3,
            chars: 1234,
            files: 1,
        },
        total: PeriodCounters {
            messages: 1234,
            chars: 5678,
            files: 12,
        },
        hourly,
        weekday: [0, 4, 0, 0, 0, 0, 3],
    };
    let rendered = render_chat_stats(&ChatStatsReport {
        nickname: " 춘식 ".to_owned(),
        tally,
        history: vec![
            entry("그전", "안영", 1_700_000_000),
            entry("안영", "춘식", 1_700_000_060_000),
        ],
        truncated: true,
    });
    let expected = "📊 춘식님의 채팅 통계 📊\n\n════════ 일반 통계 ════════\n\n🔹 오늘 기록\n  💬 채팅: 3회\n  🅰️ 글자: 1,234자\n  📁 파일: 1개\n\n🔹 전체 기록\n  💬 총 채팅: 1,234회\n  🔤 누적 글자: 5,678자\n  🅰️ 평균 글자: 4.6자\n  📁 첨부 파일: 12개\n\n\n※ 최대 10,000건 기준입니다.\n\n════════ 시간대별 통계 ════════\n\n03시  |  ██████　　　　　　  (2회)\n04시  |  ███　　　　　　　　　  (1회)\n\n13시  |  ████████████  (4회)\n\n════════ 요일별 통계 ════════\n\n일요일  |  　　　　　　　　　　　　  (0회)\n월요일  |  ████████████  (4회)\n화요일  |  　　　　　　　　　　　　  (0회)\n수요일  |  　　　　　　　　　　　　  (0회)\n목요일  |  　　　　　　　　　　　　  (0회)\n금요일  |  　　　　　　　　　　　　  (0회)\n토요일  |  █████████　　　  (3회)\n\n════════ 닉네임 이력 ════════\n\n• 그전\n    ↳ 안영 (2023-11-15 07:13)\n    ↳ 춘식 (2023-11-15 07:14)";
    assert_eq!(rendered, expected);
}

#[test]
fn empty_stats_render_placeholders() {
    let rendered = render_chat_stats(&ChatStatsReport::default());
    assert!(
        rendered.contains("시간대별 통계 ════════\n\n집계된 기록이 없습니다."),
        "{rendered}"
    );
    assert!(
        rendered.ends_with("닉네임 이력 ════════\n\n변경 이력이 없습니다."),
        "{rendered}"
    );
    assert!(rendered.contains("평균 글자: 0.0자"), "{rendered}");
    assert!(!rendered.contains("최대"), "{rendered}");
}

#[test]
fn bars_round_partial_cells_and_pad_to_twelve() {
    let empty = "　".repeat(12);
    let cases = [
        (0, 5, empty.clone()),
        (5, 0, empty.clone()),
        (5, 5, "█".repeat(12)),
        (1, 96, format!("▏{}", "　".repeat(11))),
        (1, 192, format!("▏{}", "　".repeat(11))),
        (1, 193, empty),
        (7, 16, format!("█████▎{}", "　".repeat(6))),
        (u64::MAX, u64::MAX, "█".repeat(12)),
    ];
    for (count, max, expected) in cases {
        assert_eq!(bar(count, max), expected, "bar({count}, {max})");
    }
}

#[test]
fn integers_group_by_thousands() {
    let cases = [
        (0, "0"),
        (999, "999"),
        (1_000, "1,000"),
        (123_456, "123,456"),
        (1_234_567, "1,234,567"),
    ];
    for (value, expected) in cases {
        assert_eq!(grouped(value), expected);
    }
    assert_eq!(grouped(u64::MAX), "18,446,744,073,709,551,615");
}

#[test]
fn history_timestamps_render_in_kst_or_report_missing_time() {
    assert_eq!(history_timestamp(0), "시간 정보 없음");
    assert_eq!(history_timestamp(-5), "시간 정보 없음");
    assert_eq!(history_timestamp(1_700_000_000), "2023-11-15 07:13");
    assert_eq!(history_timestamp(1_700_000_000_000), "2023-11-15 07:13");
    assert_eq!(history_timestamp(i64::MAX), "시간 정보 없음");
}

#[test]
fn history_groups_restart_when_a_previous_name_returns() {
    let rendered = render_chat_stats(&ChatStatsReport {
        history: vec![
            entry("B", "A", 30),
            entry("A", "B", 20),
            entry("", "A", 10),
            entry("X", "Y", 40),
        ],
        ..ChatStatsReport::default()
    });
    let history = rendered.rsplit("════════\n\n").next().unwrap_or_default();
    assert_eq!(
        history,
        "• (이전 없음)\n    ↳ A (1970-01-01 09:00)\n    ↳ B (1970-01-01 09:00)\n• A (1970-01-01 09:00)\n• X\n    ↳ Y (1970-01-01 09:00)"
    );
}

#[test]
fn display_names_cannot_break_lines_or_flood_the_reply() {
    assert_eq!(display_name("춘식\n@전체 공지"), "춘식 @전체 공지");
    assert_eq!(display_name("a\u{2028}b\rc\u{0007}d"), "a b c d");
    assert_eq!(display_name(&format!("  {BIDI}이름{BIDI}  ")), "이름");
    let long = "가".repeat(500);
    let shown = display_name(&long);
    assert_eq!(shown.chars().count(), 80);
    assert!(shown.ends_with('\u{2026}'));
    assert_eq!(display_name(&"x".repeat(80)), "x".repeat(80));
    assert_eq!(display_or(" \u{202e} ", "(현재 없음)"), "(현재 없음)");
}

#[test]
fn summary_text_keeps_paragraphs_and_drops_controls() {
    assert_eq!(
        summary_text(" \u{202e}요약\u{0007}\r\n끝\r다음\u{2029}줄\t탭 "),
        "요약\n끝\n다음\n줄\t탭"
    );
    assert_eq!(
        render_summary_reply(3, "  본문  "),
        "✅ 채팅 3건의 요약 완료\n\n════════════════════\n\n\n본문\n\n════════════════════"
    );
}

#[test]
fn volume_ranks_top_ten_stably_by_count() {
    let members: Vec<MemberStats> = (1..=12)
        .map(|user| member(user, (user % 3 != 0).then_some("닉"), 100 - (user % 4)))
        .collect();
    let mut stats = StatsResponse::default();
    stats.total_messages = 1_234;
    stats.active_members = 12;
    stats.top_members = members;
    let rendered = render_volume(&stats);
    let expected = "최근 7일 채팅량 Top 10\n총 1234건 · 참여 12명\n\n1. 닉 - 100건\n2. 닉 - 100건\n3. user:12 - 100건\n4. 닉 - 99건\n5. 닉 - 99건\n6. user:9 - 99건\n7. 닉 - 98건\n8. user:6 - 98건\n9. 닉 - 98건\n10. user:3 - 97건";
    assert_eq!(rendered, expected);
    assert_eq!(
        render_volume(&StatsResponse::default()),
        "최근 7일 채팅량 Top 10\n\n집계된 채팅이 없습니다."
    );
}

#[test]
fn error_text_loses_url_query_strings() {
    assert_eq!(
        without_queries(
            "iris http://iris.test/rooms/1/events?limit=500&userId=42 returned 503: busy?"
        ),
        "iris http://iris.test/rooms/1/events returned 503: busy?"
    );
}
