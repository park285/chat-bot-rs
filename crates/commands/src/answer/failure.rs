use std::error::Error;
use std::fmt;
use std::time::Duration;

use chatbot_features::promptcomposer::ComposeError;
use chatbot_guard::outputguard::Restricted;
use chatbot_observability::llmmetrics::{FailureReason, InputTokenPreflightReason};
use chatbot_platform::errorchain::Chain;
use chatbot_provider::ai::{
    BoxError, DeadlineExceeded, Failure, GenerationError, TokenUsage, is_deadline_exceeded,
    provider_failure, provider_status, provider_transport,
};
use chatbot_provider::youtube;
use chatbot_session::prompt::ProtectionError;
use chatbot_session::{CompactError, StoreError};

use super::video::VideoError;

#[derive(Debug)]
pub enum LoadError {
    Store(StoreError),
    Deadline,
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) | Self::Deadline => formatter.write_str("load answer session"),
        }
    }
}

impl Error for LoadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(source) => Some(source),
            Self::Deadline => Some(&DeadlineExceeded),
        }
    }
}

pub const GENERATION_FAILED: &str = "bot.errors.generation_failed";
pub const VIDEO_GENERATION_FAILED: &str = "bot.errors.video_generation_failed";

const INVALID_REQUEST_CODES: [&str; 4] = [
    "invalid_value",
    "unknown_parameter",
    "invalid_type",
    "missing_required_parameter",
];

#[derive(Debug)]
pub enum CountError {
    Provider(BoxError),
    Deadline,
}

impl CountError {
    pub fn as_error(&self) -> &(dyn Error + 'static) {
        match self {
            Self::Provider(source) => source.as_ref(),
            Self::Deadline => &DeadlineExceeded,
        }
    }

    pub fn unsupported(&self) -> bool {
        provider_failure(self.as_error()) == Some(Failure::InputTokenCountUnsupported)
    }

    pub fn reason(&self) -> InputTokenPreflightReason {
        let error = self.as_error();
        if is_deadline_exceeded(error) {
            return InputTokenPreflightReason::DeadlineExceeded;
        }
        if let Some(status) = provider_status(error) {
            return status_reason(status.status, status.provider_code().unwrap_or_default());
        }
        if self.unsupported() {
            InputTokenPreflightReason::Unsupported
        } else {
            InputTokenPreflightReason::Unknown
        }
    }
}

impl fmt::Display for CountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Chain(self.as_error()), formatter)
    }
}

impl Error for CountError {}

pub fn status_reason(status: u16, code: &str) -> InputTokenPreflightReason {
    match status {
        404 => InputTokenPreflightReason::NotFound,
        429 => InputTokenPreflightReason::RateLimited,
        500.. => InputTokenPreflightReason::Provider5xx,
        400..500 if INVALID_REQUEST_CODES.contains(&code) => {
            InputTokenPreflightReason::InvalidRequest
        }
        400..500 => InputTokenPreflightReason::Provider4xx,
        _ => InputTokenPreflightReason::Unknown,
    }
}

#[derive(Debug)]
pub enum GenerationFailure {
    NotStarted,
    Budget {
        remaining: Duration,
        minimum: Duration,
    },
    Deadline,
    Provider(GenerationError),
    Count {
        step: &'static str,
        error: CountError,
    },
    Compaction(StoreError),
    NotConverged,
    Video(VideoError),
    PromiseOnly,
    Restricted(Restricted),
    Protection(ProtectionError),
    Unprotected(ProtectionError),
    SessionLoad(LoadError),
    Compose(ComposeError),
}

impl GenerationFailure {
    pub fn reason(&self) -> FailureReason {
        if matches!(self, Self::Budget { .. }) {
            return FailureReason::InsufficientGenerationBudget;
        }
        if is_deadline_exceeded(self) || self.compaction_timed_out() {
            return FailureReason::DeadlineExceeded;
        }
        match provider_status(self).map(|status| status.status) {
            Some(429) => FailureReason::RateLimited,
            Some(400..500) => FailureReason::Provider4xx,
            Some(500..600) => FailureReason::Provider5xx,
            _ if provider_transport(self).is_some() => FailureReason::TransportError,
            _ => FailureReason::GeneratorError,
        }
    }

    const fn compaction_timed_out(&self) -> bool {
        matches!(
            self,
            Self::Compaction(StoreError::StartTimeout | StoreError::Compact(CompactError::Timeout))
        )
    }

    pub fn restricted(&self) -> bool {
        let mut current: Option<&(dyn Error + 'static)> = Some(self);
        while let Some(error) = current {
            if error.is::<Restricted>() {
                return true;
            }
            current = error.source();
        }
        false
    }

    pub fn partial_web_search_calls(&self) -> i64 {
        match self {
            Self::Provider(error) => error.result.web_search_calls,
            _ => 0,
        }
    }

    pub fn partial_usage(&self) -> TokenUsage {
        match self {
            Self::Provider(error) => error.result.usage,
            _ => TokenUsage::default(),
        }
    }

    pub fn message_key(&self, prompt: &str) -> &'static str {
        if provider_failure(self) == Some(Failure::VideoInputUnsupported) {
            return GENERATION_FAILED;
        }
        match youtube::extract(prompt) {
            Ok(videos) if !videos.is_empty() => VIDEO_GENERATION_FAILED,
            _ => GENERATION_FAILED,
        }
    }
}

impl fmt::Display for GenerationFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Budget { remaining, minimum } => write!(
                formatter,
                "insufficient image vision budget: remaining={remaining:?} min={minimum:?}"
            ),
            Self::NotStarted => formatter.write_str("generation admission failed"),
            Self::Deadline => formatter.write_str("generate answer"),
            Self::Provider(_) => formatter.write_str("complete answer"),
            Self::Count { step, .. } => write!(formatter, "{step}"),
            Self::Compaction(_) => formatter.write_str("compact before generation"),
            Self::NotConverged => formatter.write_str("pre-generation compaction did not converge"),
            Self::Video(_) => formatter.write_str("handle video input"),
            Self::PromiseOnly => {
                formatter.write_str("generated answer contains only a future-action promise")
            }
            Self::Restricted(_) => formatter.write_str("validate corrective answer"),
            Self::Protection(_) => formatter.write_str("protect corrective answer request"),
            Self::Unprotected(_) => formatter.write_str("create answer generation protection"),
            Self::SessionLoad(_) => formatter.write_str("answer session load failed"),
            Self::Compose(_) => formatter.write_str("recompose answer messages"),
        }
    }
}

impl Error for GenerationFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Deadline => Some(&DeadlineExceeded),
            Self::Provider(source) => Some(source),
            Self::Count { error, .. } => Some(error.as_error()),
            Self::Compaction(source) => Some(source),
            Self::SessionLoad(source) => Some(source),
            Self::Video(source) => Some(source),
            Self::Restricted(source) => Some(source),
            Self::Protection(source) | Self::Unprotected(source) => Some(source),
            Self::Compose(source) => Some(source),
            Self::NotStarted | Self::Budget { .. } | Self::NotConverged | Self::PromiseOnly => None,
        }
    }
}
