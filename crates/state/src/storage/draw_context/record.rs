use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_platform::jsonstrict;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::error::StateError;
use super::validation::{
    MAX_COORDINATION_FIELD_BYTES, MAX_FUTURE_SKEW, MAX_METADATA_BYTES, check_image, limit,
    truncate_prompt,
};

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RecordMetadata {
    prompt: String,
    edit_count: u32,
    meta: RecordMeta,
    stored_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RecordMeta {
    pub room_id: String,
    pub thread_id: String,
    pub thread_scope: i64,
    pub observed_thread_id: String,
    pub chat_log_id: String,
    pub room_type: String,
    pub room_link_id: String,
    pub user_id: String,
}

pub fn check_coordinates(meta: &RecordMeta) -> Result<(), StateError> {
    if meta.room_id.trim().is_empty() || meta.user_id.trim().is_empty() {
        return Err(StateError::CoordinationKey);
    }
    [
        ("room ID bytes", meta.room_id.as_str()),
        ("thread ID bytes", meta.thread_id.as_str()),
        ("observed thread ID bytes", meta.observed_thread_id.as_str()),
        ("chat log ID bytes", meta.chat_log_id.as_str()),
        ("room type bytes", meta.room_type.as_str()),
        ("room link ID bytes", meta.room_link_id.as_str()),
        ("user ID bytes", meta.user_id.as_str()),
    ]
    .into_iter()
    .try_for_each(|(kind, value)| limit(kind, value.trim().len(), MAX_COORDINATION_FIELD_BYTES))
}

pub struct Decoded {
    pub prompt: String,
    pub edit_count: u32,
    pub stored_at: SystemTime,
    pub meta: RecordMeta,
}

fn rfc3339(at: SystemTime) -> Option<String> {
    let nanos = i128::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()?;
    OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

fn parse_time(text: &str) -> Option<SystemTime> {
    let at = OffsetDateTime::parse(text, &Rfc3339).ok()?;
    let nanos = u64::try_from(at.unix_timestamp_nanos()).ok()?;
    Some(UNIX_EPOCH + Duration::from_nanos(nanos))
}

pub fn encode_metadata(
    prompt: &str,
    edit_count: u32,
    meta: RecordMeta,
    now: SystemTime,
) -> Result<Vec<u8>, StateError> {
    let record = RecordMetadata {
        prompt: truncate_prompt(prompt),
        edit_count,
        meta,
        stored_at: rfc3339(now).ok_or(StateError::Encoding)?,
    };
    let raw = serde_json::to_vec(&record).map_err(|_| StateError::Encoding)?;
    limit("metadata bytes", raw.len(), MAX_METADATA_BYTES)?;
    Ok(raw)
}

pub fn decode(
    image_size: usize,
    mime_type: &str,
    metadata_json: &[u8],
    now: SystemTime,
) -> Result<Decoded, StateError> {
    limit("metadata bytes", metadata_json.len(), MAX_METADATA_BYTES)?;
    let record: RecordMetadata = jsonstrict::from_slice(metadata_json)
        .map_err(|_| StateError::Invalid("malformed record"))?;
    let stored_at = parse_time(&record.stored_at)
        .filter(|at| *at > UNIX_EPOCH && *at <= now + MAX_FUTURE_SKEW)
        .ok_or(StateError::Invalid(
            "stored time is missing or in the future",
        ))?;
    check_image(image_size, mime_type)?;
    check_coordinates(&record.meta)?;
    Ok(Decoded {
        prompt: record.prompt,
        edit_count: record.edit_count,
        stored_at,
        meta: record.meta,
    })
}
