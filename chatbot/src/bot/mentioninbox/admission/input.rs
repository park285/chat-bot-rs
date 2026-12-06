use iris_client::EVENT_TYPE_MEMBER_NICKNAME_UPDATED;
use iris_client::webhook::{EventPayload, Message};
use serde::Deserialize;

use super::super::identity::canonical_positive_id;
use crate::bot::mentions::normalized_targets;
use crate::bot::types::IncomingMentionTarget;
use crate::platform::irisroute::Role;
use crate::platform::jsonstrict::{self, JsonObject};
use crate::platform::plaintext::display_name;

const THREAD_SCOPE: i64 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Admission {
    pub(in super::super) room_id: String,
    pub(in super::super) source_message: Option<String>,
    pub(in super::super) source_thread_scope: i64,
    pub(in super::super) source_thread_id: String,
    pub(in super::super) sender_user_id: String,
    pub(in super::super) sender_name: String,
    pub(in super::super) reply_thread_id: Option<String>,
    pub(in super::super) mentions: Vec<IncomingMentionTarget>,
    pub(in super::super) is_mine: bool,
    pub(in super::super) valid_route: bool,
    pub(in super::super) system_profile_event: bool,
}

impl Admission {
    pub(in super::super) fn from_message(message: &Message) -> Self {
        let payload = &message.json;
        let source_message = canonical_positive_id(&payload.chat_log_id);
        let thread_id = payload.thread_id.as_deref();
        let (source_thread_scope, source_thread_id) =
            source_thread_context(thread_id, payload.thread_scope);
        Self {
            room_id: canonical_positive_id(&message.room).unwrap_or_default(),
            reply_thread_id: reply_thread_target(
                thread_id,
                payload.thread_scope,
                source_message.as_deref(),
            ),
            source_message,
            source_thread_scope,
            source_thread_id,
            sender_user_id: payload.user_id.trim().to_owned(),
            sender_name: message
                .sender
                .as_deref()
                .map_or_else(String::new, display_name),
            mentions: normalized_targets(&webhook_mentions(message)),
            is_mine: payload.is_mine.unwrap_or(false),
            valid_route: Role::classify(&payload.route).is_some(),
            system_profile_event: is_system_profile_event(
                &payload.message_type,
                payload.event_payload.as_ref().map(EventPayload::get),
            ),
        }
    }
}

fn webhook_mentions(message: &Message) -> Vec<IncomingMentionTarget> {
    message
        .json
        .mentions
        .iter()
        .map(|mention| IncomingMentionTarget {
            user_id: mention.user_id.clone(),
            nickname: mention.nickname.clone(),
            at: mention.at.clone(),
            len: mention.len,
        })
        .collect()
}

fn source_thread_context(thread_id: Option<&str>, thread_scope: Option<i64>) -> (i64, String) {
    match thread_scope {
        Some(scope @ THREAD_SCOPE..) => thread_id
            .and_then(canonical_positive_id)
            .map_or((0, String::new()), |thread| (scope, thread)),
        _ => (1, String::new()),
    }
}

fn reply_thread_target(
    thread_id: Option<&str>,
    thread_scope: Option<i64>,
    source_message: Option<&str>,
) -> Option<String> {
    match thread_scope {
        Some(THREAD_SCOPE..) => thread_id.and_then(canonical_positive_id),
        _ => source_message.map(str::to_owned),
    }
}

#[derive(Deserialize)]
struct EventType {
    #[serde(rename = "type", default)]
    kind: Option<serde_json::Value>,
}

pub(in super::super) fn is_system_profile_event(
    type_name: &str,
    event_payload: Option<&str>,
) -> bool {
    if type_name.trim() == EVENT_TYPE_MEMBER_NICKNAME_UPDATED {
        return true;
    }
    let Some(payload) = event_payload.filter(|payload| !payload.is_empty()) else {
        return false;
    };
    let Ok(JsonObject(EventType { kind })) = jsonstrict::from_str(payload) else {
        return false;
    };
    match kind {
        Some(serde_json::Value::String(kind)) => kind.trim() == EVENT_TYPE_MEMBER_NICKNAME_UPDATED,
        _ => false,
    }
}
