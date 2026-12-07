use std::num::NonZeroUsize;

use iris_client::webhook::decode_message;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::bot::service::referenced::{Reference, ReferencedReply};
use crate::bot::service::{
    escalation, incoming, mention, queuefull, reply, split, staged, userlock,
};
use crate::bot::types::{ExecutionPartition, IncomingMessage, LockScope, MessageContext};

const CONTRACT: &str = include_str!("../testdata/contract.jsonl");

#[derive(Deserialize)]
struct Case {
    kind: String,
    input: Value,
    expected: Value,
    previous: Option<Value>,
    reason: Option<String>,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn split_case(input: &Value) -> Value {
    let limit = input["limit"]
        .as_u64()
        .and_then(|limit| usize::try_from(limit).ok());
    let limit = limit.and_then(NonZeroUsize::new).expect("positive limit");
    json!(split::split_reply_text_within(&text(input, "text"), limit))
}

fn referenced_case(input: &Value) -> Value {
    let message = IncomingMessage {
        message_type: text(input, "type"),
        thread_id: text(input, "threadId"),
        thread_scope: input["threadScope"].as_i64().unwrap_or_default(),
        attachment: text(input, "attachment"),
        room_id: text(input, "roomId"),
        chat_log_id: text(input, "chatLogId"),
        message_id: text(input, "messageId"),
        source_generation_id: input["gen"].as_i64(),
        raw_source_log_id: input["raw"].as_i64(),
        source_log_id: input["src"].as_i64(),
        ..IncomingMessage::default()
    };
    let Some(context) = ReferencedReply::parse(&message) else {
        return json!({"applicable": false, "explicit": false, "thread": false, "matches": false,
            "source_type": "", "source_log_id": "", "source_text": "", "image_urls": [],
            "image_sources": [], "media_declared": false, "visual_declared": false,
            "truncated": false, "prompt": ""});
    };
    let kinds: Vec<&str> = context
        .image_sources
        .iter()
        .map(|source| {
            source
                .media_ref()
                .map_or("url", |media| media.kind().code())
        })
        .collect();
    let (explicit, thread, matches) = match context.reference {
        Reference::Explicit => (true, false, false),
        Reference::Thread { matches } => (false, true, matches),
    };
    json!({"applicable": true, "explicit": explicit, "thread": thread, "matches": matches,
        "source_type": context.source_type.map_or("", |kind| kind.code()),
        "source_log_id": context.source_log_id, "source_text": context.source_text,
        "image_urls": context.image_urls, "image_sources": kinds,
        "media_declared": context.media_declared, "visual_declared": context.visual_declared,
        "truncated": context.truncated, "prompt": context.quoted_prompt("Q").unwrap_or_default()})
}

fn context_json(meta: &MessageContext) -> Value {
    let (thread, scope) = meta.outbound_thread().map_or(("", 0), |outbound| {
        (outbound.thread_id_str(), outbound.scope)
    });
    json!({"room_id": meta.room_id, "user_id": meta.user_id, "thread_id": meta.thread_id,
        "thread_scope": meta.thread_scope, "graft": meta.thread_from_chat_log_graft,
        "observed": meta.observed_thread_id, "sender": meta.sender_name,
        "open_chat": meta.is_open_chat(), "outbound": thread, "outbound_scope": scope,
        "session_thread": meta.session_thread_key().unwrap_or_default(),
        "lock_ask": userlock::user_lock_key(meta, LockScope::Ask).unwrap_or_default(),
        "lock_session": userlock::user_lock_key(meta, LockScope::Session).unwrap_or_default(),
        "escalation": escalation::escalation_key(meta).unwrap_or_default(),
        "queue_full": queuefull::queue_full_notice_key(&meta.room_id, "bot.errors.command_queue_full")})
}

fn webhook_case(input: &Value) -> Value {
    let Ok(message) = decode_message(text(input, "body").as_bytes()) else {
        return json!({"error": true});
    };
    let converted = incoming::incoming_message(&message);
    let mentions: Vec<Value> = converted
        .mentions
        .iter()
        .map(|target| json!({"user_id": target.user_id, "nickname": target.nickname, "at": target.at, "len": target.len}))
        .collect();
    let partition = converted
        .execution_partition
        .as_ref()
        .map_or_default(ExecutionPartition::ordering_partition_key);
    json!({"text": converted.text, "route": converted.route, "room_id": converted.room_id,
        "user_id": converted.user_id, "sender_name": converted.sender_name,
        "chat_log_id": converted.chat_log_id, "room_type": converted.room_type,
        "room_link_id": converted.room_link_id, "thread_id": converted.thread_id,
        "thread_scope": converted.thread_scope, "type": converted.message_type,
        "is_mine": converted.is_mine, "attachment": converted.attachment,
        "message_id": converted.message_id, "source_created_at_ms": converted.source_created_at_ms,
        "source_generation_id": converted.source_generation_id,
        "raw_source_log_id": converted.raw_source_log_id, "source_log_id": converted.source_log_id,
        "mentions": mentions, "partition": partition,
        "context": context_json(&MessageContext::from_incoming(&converted))})
}

fn mention_case(input: &Value) -> Value {
    let meta = MessageContext {
        user_id: text(input, "userId"),
        sender_name: text(input, "sender"),
        room_id: text(input, "roomId"),
        canonical_message_id: text(input, "canonicalId"),
        thread_id: text(input, "threadId"),
        thread_scope: input["threadScope"].as_i64().unwrap_or_default(),
        ..MessageContext::default()
    };
    let canonical = text(input, "canonical");
    let answer = text(input, "answer");
    let mut row = Map::new();
    if let Some(command) = mention::mention_reply_command(&meta, &canonical) {
        let target = command.mention.clone().expect("mention target");
        row.insert(
            "command".to_owned(),
            json!({"room_id": command.room_id, "message": command.message,
            "client_request_id": command.client_request_id, "thread_id": command.thread_id,
            "user_id": target.user_id, "nickname": target.nickname}),
        );
    }
    row.insert(
        "prepared".to_owned(),
        json!(mention::prepare_mentioned_answer(
            &meta, &canonical, &answer
        )),
    );
    if let Some(target) = mention::mentioned_answer_target(&meta, &answer) {
        row.insert(
            "target".to_owned(),
            json!({"user_id": target.user_id, "nickname": target.nickname}),
        );
    }
    let plain = reply::reply_command(&meta, "x");
    row.insert(
        "reply".to_owned(),
        json!({"client_request_id": plain.client_request_id, "thread_id": plain.thread_id}),
    );
    Value::Object(row)
}

fn files_case(input: &Value) -> Value {
    let (name, content_type) = staged::deliverable_file(&text(input, "file"), &text(input, "ct"));
    json!([name, content_type])
}

fn actual(case: &Case) -> Value {
    match case.kind.as_str() {
        "split" => split_case(&case.input),
        "referenced" => referenced_case(&case.input),
        "webhook" => webhook_case(&case.input),
        "mention" => mention_case(&case.input),
        "files" => files_case(&case.input),
        other => panic!("unknown golden kind {other}"),
    }
}

#[test]
fn contract_corpus_matches_recorded_outputs() {
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    for (index, line) in CONTRACT.lines().enumerate() {
        let case: Case = serde_json::from_str(line).expect("golden line");
        assert_eq!(
            actual(&case),
            case.expected,
            "golden case {index} ({})",
            case.kind
        );
        if let Some(previous) = &case.previous {
            assert_ne!(
                previous, &case.expected,
                "golden case {index} records no difference"
            );
            assert!(
                case.reason
                    .as_deref()
                    .is_some_and(|reason| !reason.is_empty())
            );
        }
        *kinds.entry(case.kind).or_default() += 1;
    }
    assert_eq!(
        kinds.keys().map(String::as_str).collect::<Vec<_>>(),
        ["files", "mention", "referenced", "split", "webhook"]
    );
}
