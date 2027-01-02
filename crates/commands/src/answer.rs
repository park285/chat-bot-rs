macro_rules! stage {
    ($level:ident, $context:expr, $kind:expr, $stage:expr $(, $($field:tt)+)?) => {
        tracing::$level!(
            room = %$context.room_id,
            thread_id = %$context.thread_id,
            session_thread_id = %$context.session_thread_key().unwrap_or_default(),
            user_id = %chatbot_platform::digest::log_ref(&$context.user_id),
            command_kind = $kind.into_str(),
            stage = $stage,
            $($($field)+,)?
            "answer_pipeline_stage"
        )
    };
}

mod cache;
pub mod context;
mod controller;
mod delivery;
mod engine;
pub mod failure;
mod finalize;
pub(crate) mod guarded;
mod memory;
pub mod output;
mod pipeline;
pub mod progress;
pub mod promise;
mod runtime;
pub mod video;

#[cfg(test)]
mod tests;

pub use cache::{SHARED_PROMPT_CACHE_KEY, prompt_cache_key};
pub use memory::Memory;
pub use pipeline::{Ask, ImagePreparation, PreparedImage};

pub use controller::{Controller, Parts, RESPONSE_FORMAT_NAME, Settings, SetupError};
pub use engine::DEPENDENCY_TIMEOUT;
pub use pipeline::{MAX_VISION_IMAGE_BYTES, MAX_VISION_IMAGES};
pub use runtime::{Outgoing, Question, Runtime, Staging};
