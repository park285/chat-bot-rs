use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio_util::bytes::Bytes;

use super::keys::check_coordinates;
use super::{
    ImageState, MAX_FUTURE_SKEW, MAX_METADATA_BYTES, StateError, check_image, truncate_prompt,
};
use crate::bot::types::{ImageDownloadResult, MessageContext};
use crate::platform::jsonstrict;

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RecordMetadata {
    prompt: String,
    edit_count: u32,
    meta: RecordMeta,
    stored_at: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RecordMeta {
    room_id: String,
    thread_id: String,
    thread_scope: i64,
    observed_thread_id: String,
    chat_log_id: String,
    room_type: String,
    room_link_id: String,
    user_id: String,
}

#[derive(Clone)]
pub(super) struct Decoded {
    pub(super) state: ImageState,
    pub(super) meta: MessageContext,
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

pub(super) fn encode_metadata(
    prompt: &str,
    edit_count: u32,
    meta: &MessageContext,
    now: SystemTime,
) -> Result<Vec<u8>, StateError> {
    let record = RecordMetadata {
        prompt: truncate_prompt(prompt),
        edit_count,
        meta: RecordMeta::from(meta),
        stored_at: rfc3339(now).ok_or(StateError::Encoding)?,
    };
    let raw = serde_json::to_vec(&record).map_err(|_| StateError::Encoding)?;
    super::limit("metadata bytes", raw.len(), MAX_METADATA_BYTES)?;
    Ok(raw)
}

pub(super) fn decode(
    image_data: Vec<u8>,
    mime_type: &str,
    metadata_json: &[u8],
    now: SystemTime,
) -> Result<Decoded, StateError> {
    super::limit("metadata bytes", metadata_json.len(), MAX_METADATA_BYTES)?;
    let record: RecordMetadata = jsonstrict::from_slice(metadata_json)
        .map_err(|_| StateError::Invalid("malformed record"))?;
    let stored_at = parse_time(&record.stored_at)
        .filter(|at| *at > UNIX_EPOCH && *at <= now + MAX_FUTURE_SKEW)
        .ok_or(StateError::Invalid(
            "stored time is missing or in the future",
        ))?;
    let image = ImageDownloadResult {
        data: Bytes::from(image_data),
        mime_type: mime_type.trim().to_owned(),
    };
    check_image(&image)?;
    let meta = record.meta.context();
    check_coordinates(&meta)?;
    Ok(Decoded {
        state: ImageState {
            prompt: record.prompt,
            image,
            edit_count: record.edit_count,
            stored_at,
        },
        meta,
    })
}

impl From<&MessageContext> for RecordMeta {
    fn from(meta: &MessageContext) -> Self {
        Self {
            room_id: meta.room_id.clone(),
            thread_id: meta.thread_id.clone(),
            thread_scope: meta.thread_scope,
            observed_thread_id: meta.observed_thread_id.clone(),
            chat_log_id: meta.chat_log_id.clone(),
            room_type: meta.room_type.clone(),
            room_link_id: meta.room_link_id.clone().unwrap_or_default(),
            user_id: meta.user_id.clone(),
        }
    }
}

impl RecordMeta {
    fn context(self) -> MessageContext {
        MessageContext {
            room_id: self.room_id,
            thread_id: self.thread_id,
            thread_scope: self.thread_scope,
            observed_thread_id: self.observed_thread_id,
            chat_log_id: self.chat_log_id,
            room_type: self.room_type,
            room_link_id: MessageContext::trimmed_non_empty(&self.room_link_id),
            user_id: self.user_id,
            ..MessageContext::default()
        }
    }
}
