use std::error::Error;
use std::fmt;

use thiserror::Error as DeriveError;

use super::auth::TokenError;
use super::request::BuildError;
use super::stream::ChunkFailure;
use crate::ai::DeadlineExceeded;
use crate::ai::exchange::BodyError;
use crate::ai::{CompletionResult, Failure, StatusError, TransportError};
use crate::platform::plaintext::quoted;
use crate::youtube;

const PROVIDER_FAILED: &str = "vertex ai provider request failed";
const INVALID: &str = "vertex ai response is invalid";

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
pub enum ClientError {
    #[error("vertex ai project is required")]
    ProjectRequired,
    #[error("vertex ai location is required")]
    LocationRequired,
    #[error("vertex ai model is required")]
    ModelRequired,
    #[error("gemini api key is required")]
    GeminiKeyRequired,
    #[error("gemini api model is required")]
    GeminiModelRequired,
    #[error("vertex ai thinking level must be low, medium, or high")]
    ThinkingLevel,
    #[error("vertex ai service tier must be standard or priority")]
    ServiceTier,
    #[error("gemini api key is not a valid header value")]
    InvalidApiKey,
    #[error("vertex ai base URL must be an absolute http or https URL")]
    BaseUrl,
}

#[derive(Debug, DeriveError)]
pub enum RequestFailure {
    #[error("vertex ai model parameter is invalid")]
    Model,
    #[error("read vertex ai response body")]
    Body(#[source] BodyError),
    #[error("decode vertex ai stream chunk")]
    Chunk(#[source] ChunkFailure),
    #[error("vertex ai stream exceeds limit")]
    StreamTooLarge,
    #[error("decode vertex ai token count")]
    CountBody,
}

#[derive(Debug)]
pub enum ProviderError {
    Status(Box<StatusError>),
    AgenticRejected(Box<StatusError>),
    Transport(TransportError),
    Deadline(DeadlineExceeded),
    Token(TokenError),
    Request(RequestFailure),
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AgenticRejected(_) => write!(
                formatter,
                "{}: {PROVIDER_FAILED}",
                Failure::AgenticVideoUnsupported
            ),
            Self::Status(_)
            | Self::Transport(_)
            | Self::Deadline(_)
            | Self::Token(_)
            | Self::Request(_) => formatter.write_str(PROVIDER_FAILED),
        }
    }
}

impl Error for ProviderError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Status(error) | Self::AgenticRejected(error) => Some(error.as_ref()),
            Self::Transport(error) => Some(error),
            Self::Deadline(error) => Some(error),
            Self::Token(error) => Some(error),
            Self::Request(error) => Some(error),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, DeriveError)]
pub enum Invalid {
    #[error("terminal finish reason {}: {INVALID}", quoted(.0))]
    FinishReason(String),
    #[error("empty visible text: {INVALID}")]
    EmptyText,
    #[error("prompt blocked ({0}): {INVALID}")]
    PromptBlocked(String),
    #[error("native static video input has no positive VIDEO prompt usage: {INVALID}")]
    StaticVideo,
    #[error("native agentic video input has no media navigation evidence: {INVALID}")]
    AgenticVideo,
    #[error("required Google Search was not observed: {INVALID}")]
    SearchMissing,
}

#[derive(Debug)]
pub enum CompleteFailure {
    Build(BuildError),
    Stream(ProviderError),
    Parse(Invalid),
    Validate(Invalid),
    Video(Invalid),
    Grounding(Invalid),
}

#[derive(Debug)]
pub struct CompleteError {
    pub result: Box<CompletionResult>,
    pub failure: CompleteFailure,
}

impl CompleteError {
    pub fn new(result: CompletionResult, failure: CompleteFailure) -> Self {
        Self {
            result: Box::new(result),
            failure,
        }
    }
}

impl fmt::Display for CompleteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        const CONSUME: &str = "consume vertex ai stream";
        formatter.write_str(match &self.failure {
            CompleteFailure::Build(_) => "build vertex ai completion request",
            CompleteFailure::Stream(_) => "consume vertex ai stream: stream vertex ai content",
            CompleteFailure::Parse(_) => "consume vertex ai stream: parse vertex ai stream chunk",
            CompleteFailure::Validate(_) => "consume vertex ai stream: validate vertex ai stream",
            CompleteFailure::Video(_) => CONSUME,
            CompleteFailure::Grounding(_) => "validate vertex ai grounding",
        })
    }
}

impl Error for CompleteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.failure {
            CompleteFailure::Build(error) => Some(error),
            CompleteFailure::Stream(error) => Some(error),
            CompleteFailure::Parse(error)
            | CompleteFailure::Validate(error)
            | CompleteFailure::Video(error)
            | CompleteFailure::Grounding(error) => Some(error),
        }
    }
}

#[derive(Debug, DeriveError)]
pub enum CountError {
    #[error("build vertex ai token count request")]
    Build(#[source] BuildError),
    #[error("count vertex ai input tokens")]
    Provider(#[source] ProviderError),
    #[error("count tokens: {INVALID}")]
    Invalid,
}

#[derive(Debug, DeriveError)]
pub enum VideoCountError {
    #[error("count vertex ai video tokens")]
    Provider(#[source] ProviderError),
    #[error("count video tokens: {INVALID}")]
    Invalid,
}

#[derive(Debug)]
pub enum DurationError {
    ModelRequired,
    Video {
        index: usize,
        source: youtube::Error,
    },
    TooManyVideos,
    ClipInputs,
    Counts(Vec<VideoCountError>),
}

impl fmt::Display for DurationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModelRequired => formatter.write_str("vertex ai model is required"),
            Self::Video { index, .. } => write!(formatter, "video input {index}"),
            Self::TooManyVideos => youtube::Error::TooManyVideos.fmt(formatter),
            Self::ClipInputs => formatter.write_str("video clip requires exactly one video input"),
            Self::Counts(errors) => {
                write!(
                    formatter,
                    "count video tokens: {} inputs failed",
                    errors.len()
                )
            }
        }
    }
}

impl Error for DurationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Video { source, .. } => Some(source),
            Self::Counts(errors) => errors.first().map(|error| error as &(dyn Error + 'static)),
            Self::ModelRequired | Self::TooManyVideos | Self::ClipInputs => None,
        }
    }
}
