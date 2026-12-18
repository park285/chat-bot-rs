use std::time::{Duration, Instant};

use iris_client::{MentionUserId, ReplyMention};

use crate::irisreply::reply::{literal_leading_mention, valid_reply_thread_id};
use crate::irisreply::{MAX_MARKDOWN_BYTES, MarkdownTooLarge, TextReply};
use crate::types::{MarkdownReplyCommand, MentionTarget, ReplyCommand};

fn mention(nickname: &str) -> MentionTarget {
    MentionTarget {
        user_id: 77,
        nickname: nickname.to_owned(),
    }
}

fn command(text: &str, plaintext: bool, mention: Option<MentionTarget>) -> MarkdownReplyCommand {
    MarkdownReplyCommand {
        room_id: "100".to_owned(),
        markdown: text.to_owned(),
        client_request_id: "chatbotrs:v1:1:answer:0".to_owned(),
        thread_id: "200".to_owned(),
        mention,
        open_chat: false,
        plaintext,
    }
}

fn markdown(text: &str, plaintext: bool, mention: Option<MentionTarget>) -> TextReply {
    TextReply::render_markdown(&command(text, plaintext, mention)).expect("within limit")
}

#[test]
fn thread_ids_must_be_signed_64_bit_decimals() {
    for valid in ["0", "1", "9223372036854775807", "007"] {
        assert!(valid_reply_thread_id(valid), "{valid}");
    }
    for invalid in [
        "",
        " 1",
        "-1",
        "+1",
        "1a",
        "١",
        "9223372036854775808",
        "1.0",
    ] {
        assert!(!valid_reply_thread_id(invalid), "{invalid}");
    }
}

#[test]
fn plain_reply_options_trim_and_drop_invalid_threads() {
    let reply = TextReply::plain(&ReplyCommand {
        room_id: " 100 ".to_owned(),
        message: " hi ".to_owned(),
        client_request_id: " chatbotrs:v1:1:answer:0 ".to_owned(),
        thread_id: " 12x ".to_owned(),
        mention: Some(mention("  민수  ")),
    });
    assert_eq!(
        (reply.room_id(), reply.body(), reply.rich_text()),
        (" 100 ", " hi ", false)
    );
    let options = reply.options();
    assert_eq!(
        options.meta.client_request_id.as_deref(),
        Some("chatbotrs:v1:1:answer:0")
    );
    assert_eq!(options.meta.thread_id, None);
    assert_eq!(
        options.mentions,
        [ReplyMention::by_nickname(MentionUserId::Number(77), "민수").expect("mention")]
    );
}

#[test]
fn rich_markdown_escapes_only_the_leading_mention() {
    let reply = markdown("@a.b_c\n\n**bold** @a.b_c", false, Some(mention(" a.b_c ")));
    assert!(reply.rich_text());
    assert_eq!(reply.body(), "\\@a\\.b\\_c\n\n**bold** @a.b_c");
    assert_eq!(reply.options().meta.thread_id.as_deref(), Some("200"));
    let unprefixed = markdown("**bold**", false, Some(mention("a")));
    assert_eq!(unprefixed.body(), "**bold**");
}

#[test]
fn literal_mention_keeps_non_ascii_names_intact() {
    assert_eq!(
        literal_leading_mention("@민수!\n\n본문", "민수!"),
        "\\@민수\\!\n\n본문"
    );
    assert_eq!(
        literal_leading_mention("@민수\n본문", "민수"),
        "@민수\n본문"
    );
}

#[test]
fn plaintext_markdown_is_rendered_for_kakao() {
    let plain = markdown("**bold** text", true, None);
    assert!(!plain.rich_text());
    assert_eq!(plain.body(), kakaoformat::render("**bold** text"));
    let mentioned = markdown("@민수\n\n**bold**", true, Some(mention("민수")));
    assert_eq!(
        mentioned.body(),
        format!("@민수\n\n{}", kakaoformat::render("**bold**"))
    );
}

#[test]
fn markdown_beyond_the_limit_is_rejected_before_rendering() {
    let oversized = "1. ".repeat(MAX_MARKDOWN_BYTES / 3 + 1);
    assert_eq!(
        TextReply::render_markdown(&command(&oversized, true, None)),
        Err(MarkdownTooLarge {
            bytes: oversized.len()
        })
    );
}

#[test]
fn rich_markdown_beyond_the_render_limit_is_sent_unrendered() {
    let oversized = "**a** ".repeat(MAX_MARKDOWN_BYTES / 6 + 1);
    let reply = markdown(&oversized, false, None);
    assert_eq!(
        (reply.body(), reply.rich_text()),
        (oversized.as_str(), true)
    );
    let mentioned = format!("@민수\n\n{oversized}");
    let reply = markdown(&mentioned, false, Some(mention("민수")));
    assert_eq!(reply.body(), format!("\\@민수\n\n{oversized}"));
    assert_eq!(
        TextReply::render_markdown(&command(&mentioned, true, Some(mention("민수")))),
        Err(MarkdownTooLarge {
            bytes: mentioned.len()
        })
    );
}

#[test]
fn worst_case_markdown_at_the_limit_renders_within_budget() {
    let prefix = "@민수\n\n";
    for pattern in ["1. ", "[[[[", "**a", "<", "  1. ", "> - 1. "] {
        let hostile = pattern.repeat((MAX_MARKDOWN_BYTES - prefix.len()) / pattern.len());
        for mention in [None, Some(mention("민수"))] {
            let text = mention
                .as_ref()
                .map_or_else(|| hostile.clone(), |_| format!("{prefix}{hostile}"));
            let started = Instant::now();
            let reply =
                TextReply::render_markdown(&command(&text, true, mention)).expect("within limit");
            let elapsed = started.elapsed();
            assert!(elapsed < Duration::from_secs(5), "{pattern:?}: {elapsed:?}");
            assert!(
                reply.body().len() <= text.len(),
                "{pattern:?}: {}",
                reply.body().len()
            );
        }
    }
}
