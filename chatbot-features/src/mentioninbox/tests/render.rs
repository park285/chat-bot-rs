use std::collections::HashMap;
use std::time::Duration;

use chatbot_platform::plaintext::MAX_DISPLAY_NAME_CHARS;

use super::at;
use crate::mentioninbox::render::{escape_display_name, relative_time};
use crate::mentioninbox::{
    Claim, ClaimState, Item, ItemState, LinkError, MAX_CLAIM_ITEMS, RenderError, render_digest,
};

fn claim(remaining: i64) -> Claim {
    Claim {
        id: "claim".to_owned(),
        room_id: "100".to_owned(),
        target_user_id: "20".to_owned(),
        return_message_id: "2000".to_owned(),
        reply_thread_id: "2000".to_owned(),
        reply_thread_scope: 2,
        returned_at: at(300_000),
        state: ClaimState::Preparing,
        markdown_body: String::new(),
        rich_text: true,
        body_sha256: String::new(),
        remaining_count: remaining,
        attempts: 0,
        first_attempt_at: None,
        last_attempt_at: None,
        completed_at: None,
        created_at: at(300_000),
        updated_at: at(300_000),
    }
}

fn item(sender: &str, name: &str, (scope, thread): (i64, &str), mentioned: u64) -> Item {
    Item {
        id: 1,
        room_id: "100".to_owned(),
        target_user_id: "20".to_owned(),
        source_message_id: "1000".to_owned(),
        source_thread_id: thread.to_owned(),
        sender_user_id: sender.to_owned(),
        sender_name_snapshot: name.to_owned(),
        source_thread_scope: scope,
        mentioned_at: at(mentioned),
        state: ItemState::Claimed,
        claim_id: "claim".to_owned(),
        resolution: None,
        consumed_at: None,
        created_at: at(mentioned),
        updated_at: at(mentioned),
    }
}

#[test]
fn digest_lists_each_mention_with_its_source() {
    let items = [
        item("10", "민*수", (1, ""), 299_970),
        item("11", "old", (2, "900"), 292_800),
        item("12", " \u{202e} ", (0, ""), 40_800),
    ];
    let names = HashMap::from([("11".to_owned(), " 새이름 ".to_owned())]);
    let body = render_digest(&claim(2), &items, &names).expect("render");
    assert_eq!(
        body,
        "**놓친 멘션 3건**\n\n\
         - 민\\*수 · 1분 전 · [메시지로 이동](https://short.holoshi.com/k/m/100/1000)\n\
         - 새이름 · 2시간 전 · [쓰레드로 이동](https://short.holoshi.com/k/t/100/900/1000)\n\
         - 알 수 없는 사용자 · 3일 전 · 위치 확인 불가\n\
         \n아직 2건이 남아 있습니다. 다음 활동 때 이어서 알려드립니다."
    );
}

#[test]
fn digest_rejects_empty_oversized_and_unlinkable_input() {
    let names = HashMap::new();
    assert_eq!(
        render_digest(&claim(0), &[], &names),
        Err(RenderError::NoItems)
    );
    let many = vec![item("10", "a", (1, ""), 0); MAX_CLAIM_ITEMS + 1];
    assert_eq!(
        render_digest(&claim(0), &many, &names),
        Err(RenderError::TooManyItems(MAX_CLAIM_ITEMS + 1))
    );
    let broken = [item("10", "a", (1, "900"), 0)];
    assert_eq!(
        render_digest(&claim(0), &broken, &names),
        Err(RenderError::Link(LinkError::OrdinaryWithThread))
    );
}

#[test]
fn worst_case_digest_stays_within_the_body_limit() {
    let hostile = "*".repeat(10_000);
    let items = vec![item("10", &hostile, (2, "9223372036854775807"), 0); MAX_CLAIM_ITEMS];
    let body = render_digest(&claim(i64::MAX), &items, &HashMap::new()).expect("render");
    assert!(body.chars().count() < 15_000, "{}", body.chars().count());
}

#[test]
fn blank_canonical_prefix_falls_back_to_the_snapshot() {
    let padded = format!("{}late", " ".repeat(1 << 20));
    let names = HashMap::from([("10".to_owned(), padded)]);
    let items = [item("10", "snap", (1, ""), 0)];
    let body = render_digest(&claim(0), &items, &names).expect("render");
    assert!(body.contains("snap"), "{body}");
    assert!(!body.contains("late"), "{body}");
}

#[test]
fn display_names_are_escaped_within_the_name_budget() {
    assert_eq!(escape_display_name("a_b"), "a\\_b");
    let escaped = escape_display_name(&"_".repeat(MAX_DISPLAY_NAME_CHARS));
    assert_eq!(
        escaped,
        format!("{}\u{2026}", "\\_".repeat(MAX_DISPLAY_NAME_CHARS / 2 - 1))
    );
    let plain = "a".repeat(MAX_DISPLAY_NAME_CHARS);
    assert_eq!(escape_display_name(&plain), plain);
    let marked = format!("{}\u{2026}", "*".repeat(MAX_DISPLAY_NAME_CHARS - 1));
    assert!(escape_display_name(&marked).ends_with('\u{2026}'));
}

#[test]
fn relative_time_rounds_down_with_a_one_minute_floor() {
    let returned = at(1_000_000);
    let cases = [
        (0, "1분 전"),
        (59, "1분 전"),
        (3_599, "59분 전"),
        (3_600, "1시간 전"),
        (86_399, "23시간 전"),
        (86_400, "1일 전"),
    ];
    for (seconds, expected) in cases {
        let mentioned = returned - Duration::from_secs(seconds);
        assert_eq!(relative_time(returned, mentioned), expected);
    }
    assert_eq!(relative_time(at(0), at(60)), "1분 전");
}
