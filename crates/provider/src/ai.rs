pub mod attempt;
pub mod exchange;
pub mod llm;
pub mod transport;

mod context_window;
mod error;
mod generator;
mod message;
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
pub use message::{Conversation, ConversationError, Message, Role, system_conversation};
pub use request::{
    CompletionRequest, ImageGenerationRequest, InlineImageError, InputImage,
    REASONING_EFFORT_LOWEST, ResponseFormat, Video, VideoClip, VideoProcessing, WebSearch,
    specified,
};
pub use response::{
    Citation, CompletionResult, ImageGenerationResult, InputAccounting, UsageFields,
};

use chatbot_platform::plaintext;

const GPT56_PREFIX: &str = "gpt-5.6";
const CLAUDE_PREFIX: &str = "claude-";
const REASONING_HINTS: [&str; 3] = ["thinking", "reasoning", "codex"];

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

pub fn is_gpt56_family(model: &str) -> bool {
    normalized_model(model).starts_with(GPT56_PREFIX)
}

pub fn is_claude_family(model: &str) -> bool {
    normalized_model(model).starts_with(CLAUDE_PREFIX)
}

pub fn model_uses_reasoning_budget(model: &str) -> bool {
    let normalized = normalized_model(model);
    !normalized.is_empty()
        && (normalized.starts_with(GPT56_PREFIX)
            || normalized.starts_with(CLAUDE_PREFIX)
            || REASONING_HINTS.iter().any(|hint| normalized.contains(hint)))
}

fn normalized_model(model: &str) -> String {
    plaintext::lower(model.trim())
}
