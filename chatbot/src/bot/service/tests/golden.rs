use std::num::NonZeroUsize;

use crate::bot::service::referenced::ReferencedReply;
use crate::bot::service::split::split_reply_text_within;
use crate::bot::types::IncomingMessage;

#[test]
fn reply_splitter_keeps_code_fences_within_limit_and_preserves_user_text() {
    let limit = NonZeroUsize::new(30).expect("positive limit");
    let fenced = "intro\n```rust\nlet x = 1;\nlet y = 2;\nlet z = 3;\n```\noutro";
    let parts = split_reply_text_within(fenced, limit);
    assert!(parts.len() >= 2, "{parts:?}");
    for part in &parts {
        assert!(
            part.chars().count() <= limit.get(),
            "part exceeds limit {}: {part:?}",
            limit.get()
        );
        assert!(!part.starts_with('\n'), "leading newline in {part:?}");
        assert_ne!(part.trim(), "```rust\n```", "empty fence-only part");
    }
    let joined = parts.join("\n");
    for needle in ["intro", "let x = 1;", "let y = 2;", "let z = 3;", "outro"] {
        assert!(joined.contains(needle), "missing {needle:?} in {parts:?}");
    }
}

#[test]
fn referenced_reply_returns_none_for_plain_messages() {
    let plain = IncomingMessage {
        message_type: "1".to_owned(),
        room_id: "100".to_owned(),
        chat_log_id: "50".to_owned(),
        ..IncomingMessage::default()
    };
    assert!(ReferencedReply::parse(&plain).is_none());
}
