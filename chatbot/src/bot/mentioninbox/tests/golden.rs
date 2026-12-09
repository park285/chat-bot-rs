use std::time::{Duration, SystemTime};

use crate::bot::mentioninbox::render::{escape_display_name, relative_time};
use crate::bot::mentioninbox::{
    SourceLink, canonical_positive_id, claim_id, client_request_id, markdown_sha256, short_claim_id,
};
use crate::platform::plaintext::display_name;

#[test]
fn escaped_and_plain_display_names_cap_at_80_chars_with_ellipsis() {
    let long = "가".repeat(90);
    let plain = display_name(&long);
    assert_eq!(plain.chars().count(), 80);
    assert!(plain.ends_with('…'), "{plain}");

    let long_markdown = "*_~`#".repeat(30);
    let escaped = escape_display_name(&long_markdown);
    assert!(escaped.ends_with('…'), "{escaped}");

    let bidi_padded = format!("{}민수", "\u{202e}".repeat(2000));
    assert_eq!(display_name(&bidi_padded), "");
}

#[test]
fn mentioninbox_ids_and_hashes_stay_consistent() {
    assert_eq!(canonical_positive_id("0042"), Some("42".to_owned()));
    assert_eq!(canonical_positive_id("0"), None);
    assert_eq!(canonical_positive_id("-1"), None);

    let cid = claim_id("100", "200", "300");
    assert_eq!(cid.len(), 64);
    assert!(client_request_id(&cid).starts_with("chatbotrs:mentions:"));
    assert_eq!(short_claim_id(&cid).len(), 12);
    assert_eq!(markdown_sha256("hello").len(), 64);
}

#[test]
fn mentioninbox_links_and_relative_times_stay_consistent() {
    let link = SourceLink::resolve("100", "300", "", 0).expect("link");
    assert_ne!(link.label(), "");

    let now = SystemTime::UNIX_EPOCH + Duration::from_hours(4_800_000);
    let old = SystemTime::UNIX_EPOCH;
    let rel = relative_time(now, old);
    assert!(rel.contains("200000일 전"), "{rel}");
}
