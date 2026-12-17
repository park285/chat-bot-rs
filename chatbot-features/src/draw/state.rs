mod store;

use std::time::{Duration, SystemTime};

use chatbot_state::storage::draw_context::{Scope, record::RecordMeta};

pub use chatbot_state::storage::draw_context::{
    StateError, check_image_size, scope_keys, truncate_prompt,
};
pub use store::{StateStore, prune_expired};

#[cfg(test)]
mod tests;

use crate::types::{ImageDownloadResult, MessageContext};

pub const STATE_TTL: Duration = Duration::from_hours(24);
const MAX_STORE_KEYS: usize = 2;
const MAX_USER_RECORDS: usize = 8;
const MAX_USER_ENCODED_BYTES: usize = 112 << 20;
const MAX_RECORDS: usize = 2000;
const MAX_TOTAL_ENCODED_BYTES: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageState {
    pub prompt: String,
    pub image: ImageDownloadResult,
    pub edit_count: u32,
    pub stored_at: SystemTime,
}

pub fn has_reusable_scope(meta: &MessageContext) -> bool {
    !meta.observed_thread_id.trim().is_empty()
        || !meta.thread_id.trim().is_empty()
        || (meta.is_open_chat() && !meta.chat_log_id.trim().is_empty())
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

impl<'a> From<&'a MessageContext> for Scope<'a> {
    fn from(meta: &'a MessageContext) -> Self {
        Self {
            room_id: &meta.room_id,
            user_id: &meta.user_id,
            observed_thread_id: &meta.observed_thread_id,
            thread_id: &meta.thread_id,
            chat_log_id: &meta.chat_log_id,
            open: meta.is_open_chat(),
        }
    }
}
