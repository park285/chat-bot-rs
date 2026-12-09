use crate::bot::chatstats::history_timestamp;
use crate::platform::plaintext::display_name;

#[test]
fn chatstats_display_name_strips_invisible_and_caps_at_80_chars_with_ellipsis() {
    assert_eq!(display_name("\r\n\u{200b}"), "");
    assert_eq!(display_name("a\u{202e}b\u{0007}c"), "ab c");
    let long = "가".repeat(90);
    let trimmed = display_name(&long);
    assert_eq!(trimmed.chars().count(), 80);
    assert!(trimmed.ends_with('…'), "{trimmed}");
}

#[test]
fn history_timestamp_falls_back_beyond_year_9999() {
    assert_eq!(history_timestamp(i64::MAX / 1000), "시간 정보 없음");
    assert_eq!(history_timestamp(0), "시간 정보 없음");
    assert_ne!(history_timestamp(1_700_000_000_000), "시간 정보 없음");
}
