use chatbot_features::types::{IncomingMessage, event_cursor, event_limit};
use chatbot_platform::jsonstrict::{self, nullable};
use iris_client::{RoomEventRecord, RoomEventsQuery};
use serde::Deserialize;

pub(super) const TEXT_MESSAGE_TYPE: &str = "1";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourcePayload {
    #[serde(deserialize_with = "nullable")]
    pub source_log_id: i64,
    pub raw_source_log_id: Option<i64>,
    pub source_generation_id: Option<i64>,
    #[serde(deserialize_with = "nullable")]
    pub chat_log_id: String,
    #[serde(deserialize_with = "nullable")]
    pub text: String,
    #[serde(rename = "type", deserialize_with = "nullable")]
    pub kind: String,
    #[serde(deserialize_with = "nullable")]
    pub attachment: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Attachment {
    #[serde(rename = "sd", deserialize_with = "nullable")]
    pub sliced: bool,
    #[serde(deserialize_with = "nullable")]
    pub path: String,
    #[serde(rename = "s", deserialize_with = "nullable")]
    pub size: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceIdentity {
    room: i64,
    user: i64,
    source_log: i64,
    raw_source_log: i64,
    generation: i64,
}

impl Attachment {
    pub fn parse(text: &str) -> Option<Self> {
        jsonstrict::from_str::<Option<Self>>(text)
            .ok()
            .map(Option::unwrap_or_default)
    }
}

fn positive_id(raw: &str) -> Option<i64> {
    raw.parse().ok().filter(|id| *id > 0)
}

impl SourceIdentity {
    pub fn from_message(message: &IncomingMessage) -> Option<Self> {
        let source_log_id = message
            .source_log_id
            .filter(|id| *id > 0 && *id < i64::MAX)?;
        let raw_source_log_id = message.raw_source_log_id.filter(|id| *id > 0)?;
        let source_generation_id = message.source_generation_id.filter(|id| *id >= 0)?;
        if message.chat_log_id.is_empty() {
            return None;
        }
        Some(Self {
            room: positive_id(&message.room_id)?,
            user: positive_id(&message.user_id)?,
            source_log: source_log_id,
            raw_source_log: raw_source_log_id,
            generation: source_generation_id,
        })
    }

    pub fn query(&self) -> RoomEventsQuery {
        RoomEventsQuery {
            chat_id: self.room,
            user_id: Some(self.user),
            event_type: None,
            limit: event_limit(1),
            after: None,
            before: event_cursor(self.source_log.saturating_add(1)),
            descending: true,
        }
    }

    pub fn bind(
        &self,
        event: &RoomEventRecord,
        message: &IncomingMessage,
    ) -> Option<SourcePayload> {
        let owned = event.id == self.source_log
            && event.chat_id == self.room
            && event.user_id == self.user
            && event.event_type == TEXT_MESSAGE_TYPE;
        let payload = jsonstrict::from_str::<SourcePayload>(&event.payload)
            .ok()
            .filter(|_| owned)?;
        let matches = payload.source_log_id == event.id
            && payload.raw_source_log_id == Some(self.raw_source_log)
            && payload.source_generation_id == Some(self.generation)
            && payload.chat_log_id == message.chat_log_id
            && payload.kind == TEXT_MESSAGE_TYPE
            && payload.text.trim() == message.text.trim();
        matches.then_some(payload)
    }
}
