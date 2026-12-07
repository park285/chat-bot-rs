use serde_json::Value;

use crate::bot::artifact::{Format, Request, prepare, restore};
use crate::bot::irisreply::{
    TextReply, artifact_client_request_id, batch_client_request_id, client_request_id,
    draw_image_client_request_id, image_client_request_id, truncated_hash, truncated_log_hash,
};
use crate::bot::types::{ImageReplyCommand, MarkdownReplyCommand, MentionTarget, MessageContext};

const GOLDEN: &str = include_str!("../testdata/golden.jsonl");

fn text<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or_default()
}

fn optional(record: &Value, key: &str) -> Option<String> {
    record[key].as_str().map(str::to_owned)
}

fn meta(record: &Value) -> MessageContext {
    MessageContext {
        canonical_message_id: text(record, "canonical").to_owned(),
        ..MessageContext::default()
    }
}

fn check_artifact(record: &Value) -> bool {
    let template = prepare(&Request {
        format: Format::Txt,
        file_name: "notes.txt",
        language: "",
        content: "x",
    })
    .expect("template artifact");
    let prepared = restore(
        Format::Txt,
        text(record, "file_name"),
        template.content_type(),
        text(record, "content").as_bytes(),
    )
    .expect("restored artifact");
    artifact_client_request_id(&meta(record), &prepared).unwrap_or_default() == text(record, "out")
}

fn check_batch(record: &Value) -> bool {
    let commands: Vec<ImageReplyCommand> = record["ids"].as_array().map_or_default(|ids| {
        ids.iter()
            .map(|id| ImageReplyCommand {
                client_request_id: id.as_str().unwrap_or_default().to_owned(),
                ..ImageReplyCommand::default()
            })
            .collect()
    });
    batch_client_request_id(&commands).unwrap_or_default() == text(record, "out")
}

fn check_text(record: &Value) -> bool {
    let Ok(reply) = TextReply::render_markdown(&MarkdownReplyCommand {
        room_id: "100".to_owned(),
        markdown: text(record, "markdown").to_owned(),
        client_request_id: text(record, "request").to_owned(),
        thread_id: text(record, "thread").to_owned(),
        mention: optional(record, "nickname").map(|nickname| MentionTarget {
            user_id: 1,
            nickname,
        }),
        open_chat: false,
        plaintext: record["plaintext"] == true,
    }) else {
        return false;
    };
    reply.body() == text(record, "body")
        && reply.options().meta.thread_id == optional(record, "thread_out")
        && reply.options().meta.client_request_id == optional(record, "request_out")
}

fn check(record: &Value) -> bool {
    let out = text(record, "out");
    match text(record, "kind") {
        "client_request_id" => {
            let ordinal = record["ordinal"]
                .as_u64()
                .and_then(|value| usize::try_from(value).ok());
            client_request_id(
                &meta(record),
                text(record, "phase"),
                ordinal.unwrap_or_default(),
            )
            .unwrap_or_default()
                == out
        }
        "artifact" => check_artifact(record),
        "draw_image" => {
            draw_image_client_request_id(&meta(record), text(record, "payload")).unwrap_or_default()
                == out
        }
        "image" => {
            image_client_request_id(&meta(record), text(record, "data").as_bytes())
                .unwrap_or_default()
                == out
        }
        "batch" => check_batch(record),
        "log_hash" => {
            truncated_log_hash(text(record, "in")).unwrap_or_default() == out
                && truncated_hash(text(record, "in")) == text(record, "hash")
        }
        "text" => check_text(record),
        _ => false,
    }
}

#[test]
fn reference_vectors_match() {
    let records: Vec<Value> = GOLDEN
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden line"))
        .collect();
    let mismatches: Vec<&Value> = records.iter().filter(|record| !check(record)).collect();
    assert!(records.len() > 100, "{}", records.len());
    assert_eq!(
        mismatches.len(),
        0,
        "{} of {}: {:?}",
        mismatches.len(),
        records.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );
}
