use std::time::{Duration, Instant};

use crate::plaintext::{MAX_DISPLAY_NAME_CHARS, display_name};

#[test]
fn names_lose_bidi_controls_and_keep_single_spaces() {
    for (raw, want) in [
        (" a\t\n b\u{200f}c\u{0007}d ", "a bc d"),
        ("춘식\u{2028}\u{2029}이", "춘식 이"),
        ("\u{202e}evil\u{202c}  name", "evil name"),
        ("\u{2066}\u{2069}", ""),
        ("   ", ""),
        ("\u{200b} \u{feff}\u{3164}", ""),
        ("\u{2800}\u{ffa0}\u{e0041}", ""),
        ("\u{200b}춘식\u{200d}", "\u{200b}춘식\u{200d}"),
    ] {
        assert_eq!(display_name(raw), want, "{raw:?}");
    }
}

#[test]
fn long_names_end_in_an_ellipsis_within_the_budget() {
    let long = display_name(&"가".repeat(MAX_DISPLAY_NAME_CHARS + 10));
    assert_eq!(long.chars().count(), MAX_DISPLAY_NAME_CHARS);
    assert!(long.ends_with('\u{2026}'), "{long}");
    let exact = "가".repeat(MAX_DISPLAY_NAME_CHARS);
    assert_eq!(display_name(&exact), exact);
}

#[test]
fn invisible_padding_never_renders_as_a_bare_ellipsis() {
    let padded = format!("{}name", " \u{200e}".repeat(1 << 18));
    let started = Instant::now();
    assert_eq!(display_name(&padded), "");
    assert!(started.elapsed() < Duration::from_secs(1));
    let visible = format!("name{}", " ".repeat(1 << 18));
    assert_eq!(display_name(&visible), "name\u{2026}");
}
