use iris_client::EVENT_TYPE_MEMBER_NICKNAME_UPDATED;
use iris_client::webhook::{EventPayload, Message, WebhookMention};
use serde::Deserialize;

use crate::bot::parse::webhook_execution_partition;
use crate::bot::types::{IncomingMentionTarget, IncomingMessage};
use crate::platform::jsonstrict::{self, JsonObject};

pub fn incoming_message(message: &Message) -> IncomingMessage {
    let json = &message.json;
    let message_type = json.message_type.trim();
    let payload_type = json.event_payload.as_ref().and_then(event_payload_type);
    let message_type = match payload_type.as_deref() {
        Some(payload_type) if message_type.is_empty() => payload_type,
        _ => message_type,
    };
    let text = nickname_update_text(
        json.event_payload.as_ref(),
        message_type,
        payload_type.as_deref(),
    )
    .unwrap_or_else(|| message.msg.clone());
    IncomingMessage {
        text,
        route: json.route.trim().to_owned(),
        room_id: message.room.trim().to_owned(),
        user_id: json.user_id.trim().to_owned(),
        sender_name: message
            .sender
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        mentions: mention_targets(&json.mentions),
        chat_log_id: json.chat_log_id.trim().to_owned(),
        room_type: json.room_type.trim().to_owned(),
        room_link_id: json.room_link_id.trim().to_owned(),
        thread_id: json
            .thread_id
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        thread_scope: json
            .thread_scope
            .filter(|scope| *scope > 0)
            .unwrap_or_default(),
        message_type: message_type.to_owned(),
        is_mine: json.is_mine.unwrap_or_default(),
        attachment: json.attachment.clone(),
        message_id: json.message_id.trim().to_owned(),
        source_created_at_ms: json.source_created_at_ms,
        source_generation_id: json.source_generation_id,
        raw_source_log_id: json.raw_source_log_id,
        source_log_id: json.source_log_id,
        execution_partition: Some(webhook_execution_partition(message)),
        ..IncomingMessage::default()
    }
}

fn mention_targets(mentions: &[WebhookMention]) -> Vec<IncomingMentionTarget> {
    mentions
        .iter()
        .filter(|mention| !mention.user_id.trim().is_empty())
        .map(|mention| IncomingMentionTarget {
            user_id: mention.user_id.trim().to_owned(),
            nickname: mention.nickname.trim().to_owned(),
            at: mention.at.clone(),
            len: mention.len,
        })
        .collect()
}

fn nickname_update_text(
    payload: Option<&EventPayload>,
    message_type: &str,
    payload_type: Option<&str>,
) -> Option<String> {
    let payload = payload?;
    let declared = message_type == EVENT_TYPE_MEMBER_NICKNAME_UPDATED
        || payload_type == Some(EVENT_TYPE_MEMBER_NICKNAME_UPDATED);
    let text = payload.get().trim();
    (declared && !text.is_empty()).then(|| text.to_owned())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PayloadHeader {
    #[serde(rename = "type")]
    payload_type: Option<String>,
}

pub fn event_payload_type(payload: &EventPayload) -> Option<String> {
    let raw = payload.get().trim();
    if raw.is_empty() {
        return None;
    }
    let header = jsonstrict::from_str::<Option<JsonObject<PayloadHeader>>>(raw)
        .ok()?
        .map_or_default(|JsonObject(header)| header);
    let payload_type = header.payload_type.unwrap_or_default();
    let payload_type = payload_type.trim();
    (!payload_type.is_empty()).then(|| payload_type.to_owned())
}
