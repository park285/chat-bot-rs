use std::fmt::Write;

use super::{MAX_COORDINATION_FIELD_BYTES, StateError, limit};
use crate::bot::types::MessageContext;

const KEY_PREFIX: &str = "bot:draw:state:";
const THREAD_SCOPE: &str = "thread:";
const ANCHOR_SCOPE: &str = "anchor:";
const ROOM_ROOT_SCOPE: &str = "room-root";

pub fn has_reusable_scope(meta: &MessageContext) -> bool {
    !meta.observed_thread_id.trim().is_empty()
        || !meta.thread_id.trim().is_empty()
        || (meta.is_open_chat() && !meta.chat_log_id.trim().is_empty())
}

pub fn scope_keys(meta: &MessageContext) -> Result<Vec<String>, StateError> {
    let room = meta.room_id.trim();
    let user = meta.user_id.trim();
    if room.is_empty() || user.is_empty() {
        return Err(StateError::CoordinationKey);
    }
    let user = escape(user);
    let key = |scope: &str| format!("{KEY_PREFIX}{{{}:{user}}}:{scope}:{user}", escape(room));
    let observed = meta.observed_thread_id.trim();
    if !observed.is_empty() {
        let mut keys = vec![key(&format!("{THREAD_SCOPE}{}", escape(observed)))];
        if meta.is_open_chat() {
            keys.push(key(&format!("{ANCHOR_SCOPE}{}", escape(observed))));
        }
        return Ok(keys);
    }
    let thread = meta.thread_id.trim();
    if !thread.is_empty() {
        return Ok(vec![key(&format!("{THREAD_SCOPE}{}", escape(thread)))]);
    }
    let anchor = meta.chat_log_id.trim();
    if meta.is_open_chat() && !anchor.is_empty() {
        return Ok(vec![key(&format!("{ANCHOR_SCOPE}{}", escape(anchor)))]);
    }
    Ok(vec![key(ROOM_ROOT_SCOPE)])
}

pub(super) fn check_coordinates(meta: &MessageContext) -> Result<(), StateError> {
    if meta.room_id.trim().is_empty() || meta.user_id.trim().is_empty() {
        return Err(StateError::CoordinationKey);
    }
    [
        ("room ID bytes", meta.room_id.as_str()),
        ("thread ID bytes", meta.thread_id.as_str()),
        ("observed thread ID bytes", meta.observed_thread_id.as_str()),
        ("chat log ID bytes", meta.chat_log_id.as_str()),
        ("room type bytes", meta.room_type.as_str()),
        (
            "room link ID bytes",
            meta.room_link_id.as_deref().unwrap_or_default(),
        ),
        ("user ID bytes", meta.user_id.as_str()),
    ]
    .into_iter()
    .try_for_each(|(kind, value)| limit(kind, value.trim().len(), MAX_COORDINATION_FIELD_BYTES))
}

fn escape(part: &str) -> String {
    query_escape(part.trim())
}

pub(super) fn query_escape(part: &str) -> String {
    let mut escaped = String::with_capacity(part.len());
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(char::from(byte));
            }
            b' ' => escaped.push('+'),
            _ => {
                let _ = write!(escaped, "%{byte:02X}");
            }
        }
    }
    escaped
}
