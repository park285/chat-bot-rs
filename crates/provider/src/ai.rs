pub mod attempt;
pub mod exchange;
pub mod llm;
pub mod transport;

mod context_window;
mod conversation;
mod error;
mod generator;
mod message;
mod model_family;
mod request;
mod response;
#[cfg(test)]
mod tests;

pub use chatbot_observability::analytics::TokenUsage;
pub use context_window::{ContextWindow, ContextWindowResolver, ContextWindowSource};
pub use error::{
    DeadlineExceeded, Failure, StatusError, TransportError, is_deadline_exceeded, provider_failure,
    provider_status, provider_transport,
};
pub use generator::{
    BoxError, Counting, Estimating, Generation, GenerationError, Generator, InputTokenCounter,
    VideoEstimator,
};

pub use conversation::{Conversation, ConversationError, system_conversation};
pub use request::{
    CompletionRequest, ImageGenerationRequest, InlineImageError, InputImage,
    REASONING_EFFORT_LOWEST, ResponseFormat, Video, VideoClip, VideoProcessing, WebSearch,
    specified,
};
pub use response::{
    Citation, CompletionResult, ImageGenerationResult, InputAccounting, UsageFields,
};

pub use message::{Message, Role};
pub use model_family::{is_claude_family, is_gpt56_family, model_uses_reasoning_budget};

pub fn token_usage(usage: ::llm::Usage) -> TokenUsage {
    TokenUsage {
        input: usage.input.unwrap_or_default(),
        output: usage.output.unwrap_or_default(),
        total: usage.total.unwrap_or_default(),
        cached_input: usage.cached_input.unwrap_or_default(),
        cache_write: usage.cache_write.unwrap_or_default(),
        reasoning_output: usage.reasoning_output.unwrap_or_default(),
        tool_use_input: usage.tool_use_input.unwrap_or_default(),
    }
}
