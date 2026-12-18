use std::time::{Duration, Instant};

use chatbot_features::types::IncomingMessage;

use crate::referenced::{
    MAX_ATTACHMENT_BYTES, MAX_QUOTED_REPLY_CHARS, ReferencedReply, TRUNCATED_QUOTED_REPLY_HEADER,
};

fn reply(attachment: String) -> IncomingMessage {
    IncomingMessage {
        message_type: "26".to_owned(),
        room_id: "505".to_owned(),
        attachment,
        ..IncomingMessage::default()
    }
}

fn parse(attachment: String) -> ReferencedReply {
    ReferencedReply::parse(&reply(attachment)).expect("explicit reply applies")
}

#[test]
fn quoted_source_is_cut_at_the_character_bound() {
    let source = "가".repeat(MAX_QUOTED_REPLY_CHARS + 10);
    let context = parse(format!(r#"{{"src_type":"1","src_message":"{source}"}}"#));
    let prompt = context.quoted_prompt("질문").expect("quoted prompt");
    assert!(prompt.starts_with(TRUNCATED_QUOTED_REPLY_HEADER));
    assert_eq!(prompt.matches('가').count(), MAX_QUOTED_REPLY_CHARS);
}

#[test]
fn oversized_attachment_is_not_decoded() {
    let source = "a".repeat(MAX_ATTACHMENT_BYTES);
    let context = parse(format!(r#"{{"src_type":"1","src_message":"{source}"}}"#));
    assert_eq!(context.source_text, "");
    assert_eq!(context.quoted_prompt("질문"), None);
}

#[test]
fn image_lists_past_the_media_bound_are_dropped_as_truncated() {
    let images: Vec<String> = (0..11)
        .map(|index| format!(r#"{{"url":"https://img.example/{index}.jpg"}}"#))
        .collect();
    let context = parse(format!(
        r#"{{"src_type":"27","src_message":"m","src_images":[{}]}}"#,
        images.join(",")
    ));
    assert_eq!(context.image_urls, Vec::<String>::new());
    assert!(context.truncated);
}

#[test]
fn largest_accepted_attachment_parses_within_budget() {
    let entries = vec![r#"{"url":""}"#; (MAX_ATTACHMENT_BYTES - 64) / 11].join(",");
    let attachment = format!(r#"{{"src_type":"27","src_message":"m","src_images":[{entries}]}}"#);
    assert!(attachment.len() <= MAX_ATTACHMENT_BYTES);
    let started = Instant::now();
    let context = parse(attachment);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(context.truncated);
    let nested = format!(
        r#"{{"src_type":"1","src_message":"m","x":{}{}}}"#,
        "[".repeat(100_000),
        "]".repeat(100_000)
    );
    let started = Instant::now();
    let context = parse(nested);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(context.source_text, "");
}
