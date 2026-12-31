use std::assert_matches;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;

use super::{ADMIN, Fixture, HOUR, MEMORY_DELETE, MINUTE, SESSION_RESET, actions, event};
use crate::audit::{
    Error, Event, InvalidCursor, ListOptions, ListPage, decode_cursor, encode_cursor, render_chat,
};

#[tokio::test]
async fn since_filters_the_window_and_reports_more_pages() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, Duration::from_hours(24));
    for (action, age) in [
        (SESSION_RESET, 3 * HOUR),
        (MEMORY_DELETE, 90 * MINUTE),
        (MEMORY_DELETE, 30 * MINUTE),
    ] {
        fixture.append(&log, event(action), fixture.now - age).await;
    }
    let options = ListOptions {
        limit: 1,
        since: Some(fixture.now - 2 * HOUR),
        ..ListOptions::default()
    };
    let page = fixture.list(&log, options).await;
    assert_eq!(actions(&page), [MEMORY_DELETE]);
    assert_eq!((page.has_more, page.total_count), (true, 2));
    assert_eq!(page.next_cursor, Some(encode_cursor(1)));
    fixture.close().await;
}

#[tokio::test]
async fn an_offset_past_the_filtered_rows_returns_an_empty_page() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, Duration::from_hours(24));
    for age in [45 * MINUTE, 30 * MINUTE] {
        fixture
            .append(&log, event(MEMORY_DELETE), fixture.now - age)
            .await;
    }
    let options = ListOptions {
        limit: 10,
        offset: 5,
        since: Some(fixture.now - HOUR),
        ..ListOptions::default()
    };
    let page = fixture.list(&log, options).await;
    let want = ListPage {
        total_count: 2,
        ..ListPage::default()
    };
    assert_eq!(page, want);
    fixture.close().await;
}

#[tokio::test]
async fn the_since_boundary_is_inclusive() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, Duration::from_hours(24));
    let since = fixture.now - 2 * HOUR;
    fixture.append(&log, event(SESSION_RESET), since).await;
    let options = ListOptions {
        limit: 10,
        since: Some(since),
        ..ListOptions::default()
    };
    let page = fixture.list(&log, options).await;
    assert_eq!(actions(&page), [SESSION_RESET]);
    assert_eq!(page.total_count, 1);
    fixture.close().await;
}

#[tokio::test]
async fn the_next_cursor_continues_from_the_previous_page() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, Duration::from_hours(24));
    for minute in 0..3 {
        let entry = Event {
            user_id: format!("user-{minute}"),
            ..event(MEMORY_DELETE)
        };
        fixture
            .append(&log, entry, fixture.now + MINUTE * minute)
            .await;
    }
    let first = ListOptions {
        limit: 1,
        ..ListOptions::default()
    };
    let first = fixture.list(&log, first).await;
    assert!(first.has_more);
    let second = ListOptions {
        limit: 1,
        offset: 99,
        cursor: first.next_cursor,
        ..ListOptions::default()
    };
    let second = fixture.list(&log, second).await;
    assert_eq!(second.items[0].user_id, "user-1");
    assert_eq!(second.total_count, 3);
    let last = fixture
        .list(
            &log,
            ListOptions {
                limit: 1,
                cursor: second.next_cursor,
                ..ListOptions::default()
            },
        )
        .await;
    assert_eq!(last.items[0].user_id, "user-0");
    assert!(!last.has_more);
    assert_eq!(last.next_cursor, None);
    fixture.close().await;
}

#[tokio::test]
async fn an_invalid_cursor_is_reported_as_such() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, HOUR);
    let options = ListOptions {
        limit: 10,
        cursor: Some("not-a-number".to_owned()),
        ..ListOptions::default()
    };
    let error = log
        .list_at(options, fixture.now)
        .await
        .expect_err("invalid cursor");
    assert_matches!(error, Error::InvalidCursor(InvalidCursor), "{error:?}");
    assert_eq!(
        Chain(&error).to_string(),
        "normalize audit list: decode audit cursor: invalid admin audit cursor"
    );
    fixture.close().await;
}

#[tokio::test]
async fn trimming_keeps_the_newest_appends_even_with_equal_timestamps() {
    let fixture = Fixture::open().await;
    let log = fixture.log(2, Duration::ZERO);
    for action in ["first", "second", "third"] {
        fixture.append(&log, event(action), fixture.now).await;
    }
    let page = fixture.list(&log, ListOptions::default()).await;
    assert_eq!(actions(&page), ["third", "second"]);
    assert_eq!(page.total_count, 2);
    fixture.close().await;
}

#[tokio::test]
async fn entries_are_trimmed_and_stored_in_the_audit_layout() {
    let fixture = Fixture::open().await;
    let log = fixture.log(10, HOUR);
    let entry = Event {
        action: " session_reset\t".to_owned(),
        admin_user_id: format!(" {ADMIN} "),
        room_id: "room <&>".to_owned(),
        thread_id: "  ".to_owned(),
        user_id: "a\u{2028}\"user\"".to_owned(),
    };
    fixture
        .append(&log, entry, fixture.now + Duration::from_millis(987))
        .await;
    let created: String = fixture
        .scalar("SELECT created_utc FROM chatbot_admin_audit")
        .await;
    let payload: Vec<u8> = fixture
        .scalar("SELECT payload FROM chatbot_admin_audit")
        .await;
    assert_eq!(created, "2026-03-13T12:00:00.000000000Z");
    assert_eq!(
        String::from_utf8(payload).expect("UTF-8 payload"),
        "{\"action\":\"session_reset\",\"adminUserId\":\"admin-1\",\"roomId\":\"room <&>\",\"userId\":\"a\u{2028}\\\"user\\\"\",\"createdAt\":\"2026-03-13T12:00:00Z\"}"
    );
    fixture.close().await;
}

#[test]
fn cursors_round_trip_and_reject_malformed_input() {
    for offset in [0, 1, 50, 123_456_789] {
        assert_eq!(decode_cursor(&encode_cursor(offset)), Ok(offset));
    }
    for (raw, want) in [
        ("", Ok(0)),
        ("  ", Ok(0)),
        (" 1\n", Ok(1)),
        ("1\n2", Err(InvalidCursor)),
        ("+1", Err(InvalidCursor)),
        ("-0", Err(InvalidCursor)),
        ("-1", Err(InvalidCursor)),
        ("9223372036854775808", Err(InvalidCursor)),
        ("b2Zmc2V0OjE", Err(InvalidCursor)),
    ] {
        assert_eq!(decode_cursor(raw), want, "{raw:?}");
    }
}

#[test]
fn chat_rendering_matches_the_admin_text() {
    let page = ListPage {
        items: vec![crate::audit::Entry {
            action: SESSION_RESET.to_owned(),
            admin_user_id: ADMIN.to_owned(),
            room_id: "room".to_owned(),
            created_at: "2026-03-13T12:00:00Z".to_owned(),
            ..crate::audit::Entry::default()
        }],
        has_more: true,
        total_count: 7,
        next_cursor: Some(encode_cursor(1)),
    };
    assert_eq!(
        render_chat(&page),
        "관리자 감사: returned=1 total=7 hasMore=true\n1. 2026-03-13T12:00:00Z session_reset admin=admin-1 room=room thread= user=\nnextCursor=1"
    );
    assert_eq!(
        render_chat(&ListPage::default()),
        "관리자 감사: returned=0 total=0 hasMore=false"
    );
}
