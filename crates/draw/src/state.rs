mod store;

pub use chatbot_state::storage::draw_context::{
    StateError, check_image_size, scope_keys, truncate_prompt,
};
pub use store::{StateStore, prune_expired};

#[cfg(test)]
mod tests;

use chatbot_features::types::MessageContext;
pub use store::{ImageState, STATE_TTL};

pub fn has_reusable_scope(meta: &MessageContext) -> bool {
    !meta.observed_thread_id.trim().is_empty()
        || !meta.thread_id.trim().is_empty()
        || (meta.is_open_chat() && !meta.chat_log_id.trim().is_empty())
}
