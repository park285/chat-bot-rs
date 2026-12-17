use chatbot_platform::key::escape_key_part;

use super::record::RecordMeta;
use super::{MAX_COORDINATION_FIELD_BYTES, StateError, limit};

const KEY_PREFIX: &str = "bot:draw:state:";
const THREAD_SCOPE: &str = "thread:";
const ANCHOR_SCOPE: &str = "anchor:";
const ROOM_ROOT_SCOPE: &str = "room-root";

pub struct Scope<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
    pub observed_thread_id: &'a str,
    pub thread_id: &'a str,
    pub chat_log_id: &'a str,
    pub open: bool,
}

impl<'a> From<&'a RecordMeta> for Scope<'a> {
    fn from(meta: &'a RecordMeta) -> Self {
        Self {
            room_id: &meta.room_id,
            user_id: &meta.user_id,
            observed_thread_id: &meta.observed_thread_id,
            thread_id: &meta.thread_id,
            chat_log_id: &meta.chat_log_id,
            open: chatbot_platform::irisroute::is_open_chat(
                &meta.room_type,
                Some(&meta.room_link_id),
            ),
        }
    }
}

pub fn scope_keys<'a>(source: impl Into<Scope<'a>>) -> Result<Vec<String>, StateError> {
    let meta = source.into();
    let room = meta.room_id.trim();
    let user = meta.user_id.trim();
    if room.is_empty() || user.is_empty() {
        return Err(StateError::CoordinationKey);
    }
    let user = escape_key_part(user);
    let room = escape_key_part(room);
    let key = |scope: &str| format!("{KEY_PREFIX}{{{room}:{user}}}:{scope}:{user}");
    let observed = meta.observed_thread_id.trim();
    if !observed.is_empty() {
        let mut keys = vec![key(&format!("{THREAD_SCOPE}{}", escape_key_part(observed)))];
        if meta.open {
            keys.push(key(&format!("{ANCHOR_SCOPE}{}", escape_key_part(observed))));
        }
        return Ok(keys);
    }
    let thread = meta.thread_id.trim();
    if !thread.is_empty() {
        return Ok(vec![key(&format!(
            "{THREAD_SCOPE}{}",
            escape_key_part(thread)
        ))]);
    }
    let anchor = meta.chat_log_id.trim();
    if meta.open && !anchor.is_empty() {
        return Ok(vec![key(&format!(
            "{ANCHOR_SCOPE}{}",
            escape_key_part(anchor)
        ))]);
    }
    Ok(vec![key(ROOM_ROOT_SCOPE)])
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
