mod store;

use std::time::{Duration, SystemTime};

pub use chatbot_state::storage::draw_context::{
    StateError, check_image_size, scope_keys, truncate_prompt,
};
pub use store::{StateStore, prune_expired};

#[cfg(test)]
mod tests;

use chatbot_features::types::{ImageDownloadResult, MessageContext};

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
