mod generate;
mod job;
mod loader;
mod prompt;

use std::sync::Arc;
use std::time::Duration;

use chatbot_guard::promptguard::BlockingGuard;
use chatbot_observability::Metrics;
use chatbot_provider::ai::Generator;
use chatbot_session::prompt::Store;

use super::cursor::SummaryCursors;

pub use loader::{
    MAX_LOOKBACK_SECONDS, MessageFilter, PAGE_LIMIT, SelectedMessages, is_useful_message,
    recent_messages_request, select_messages,
};
pub(super) use prompt::speaker_nicknames;
pub use prompt::{
    MAX_MESSAGE_INPUT_BYTES, MAX_PROMPT_MESSAGES_BYTES, MAX_SPEAKER_INPUT_BYTES, MESSAGE_CHARS,
    OMITTED_CONTENT, PromptMessage, SPEAKER_CHARS, SourceMessage, prompt_messages_json,
};

const REPLY_HEADING: &str = "✅ 채팅 ";
const SEPARATOR: &str = "════════════════════";
pub(super) const MAX_JOB_DURATION: Duration = Duration::from_hours(24);
pub const FINISH_RESERVE: Duration = Duration::from_secs(30);

pub fn render_summary_reply(count: usize, summary: &str) -> String {
    format!(
        "{REPLY_HEADING}{count}건의 요약 완료\n\n{SEPARATOR}\n\n\n{}\n\n{SEPARATOR}",
        summary.trim()
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobLimits {
    timeout: Duration,
    max_queue_age: Duration,
}

impl JobLimits {
    pub fn new(timeout: Duration, max_queue_age: Duration) -> Option<Self> {
        let valid = |limit: Duration| !limit.is_zero() && limit <= MAX_JOB_DURATION;
        (valid(timeout) && valid(max_queue_age)).then_some(Self {
            timeout,
            max_queue_age,
        })
    }

    pub const fn timeout(self) -> Duration {
        self.timeout
    }

    pub const fn max_queue_age(self) -> Duration {
        self.max_queue_age
    }

    pub fn generation_budget(self) -> Duration {
        self.timeout
            .saturating_sub(FINISH_RESERVE)
            .max(self.timeout / 2)
    }
}

pub struct Summarizer {
    pub generator: Arc<dyn Generator>,
    pub guard: BlockingGuard,
    pub prompts: Arc<Store>,
    pub metrics: Arc<Metrics>,
    pub cursors: SummaryCursors,
    pub model: String,
    pub limits: JobLimits,
}
