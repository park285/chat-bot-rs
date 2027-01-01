use std::error::Error as StdError;
use std::fmt;

use thiserror::Error;

use super::request::{BuildError, EffortError};
use super::response::Invalid;
use chatbot_provider::ai::DeadlineExceeded;
use chatbot_provider::ai::exchange::{BodyError, StreamError};
use chatbot_provider::ai::{CompletionResult, StatusError, TransportError};
use llm::anthropic::AccumulateError;

const PROVIDER_REQUEST_FAILED: &str = "claude provider request failed";

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ClientError {
    #[error("claude api key is required")]
    EmptyApiKey,
    #[error("claude api key is not a valid header value")]
    InvalidApiKey,
    #[error("claude workspace id is not a valid header value")]
    InvalidWorkspaceId,
    #[error("claude model is required")]
    EmptyModel,
    #[error("configure claude effort")]
    Effort(#[source] EffortError),
    #[error(
        "claude base url must be an absolute http(s) url without credentials, query or fragment"
    )]
    BaseUrl,
}

#[derive(Debug, Error)]
pub enum RequestFailure {
    #[error("read claude stream")]
    Stream(#[source] StreamError),
    #[error("read claude response body")]
    Body(#[source] BodyError),
    #[error("decode claude stream event")]
    Event,
    #[error("decode claude token count")]
    CountBody,
    #[error("claude token count is not JSON")]
    NotJson,
}

#[derive(Debug)]
pub enum ProviderError {
    Status(Box<StatusError>),
    Transport(TransportError),
    Deadline(DeadlineExceeded),
    Request(RequestFailure),
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(_) | Self::Transport(_) | Self::Deadline(_) | Self::Request(_) => {
                formatter.write_str(PROVIDER_REQUEST_FAILED)
            }
        }
    }
}

impl StdError for ProviderError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Status(source) => Some(source.as_ref()),
            Self::Transport(source) => Some(source),
            Self::Deadline(source) => Some(source),
            Self::Request(source) => Some(source),
        }
    }
}

#[derive(Debug)]
pub enum CompleteFailure {
    Build(BuildError),
    Stream(ProviderError),
    Accumulate(AccumulateError),
    Validate(Invalid),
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
        match &self.failure {
            CompleteFailure::Build(_) => formatter.write_str("build claude request"),
            CompleteFailure::Stream(_) => formatter.write_str("stream claude message"),
            CompleteFailure::Accumulate(_) => {
                formatter.write_str("accumulate claude stream: claude response is invalid")
            }
            CompleteFailure::Validate(_) => formatter.write_str("validate claude response"),
        }
    }
}

impl StdError for CompleteError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match &self.failure {
            CompleteFailure::Build(source) => Some(source),
            CompleteFailure::Stream(source) => Some(source),
            CompleteFailure::Accumulate(source) => Some(source),
            CompleteFailure::Validate(source) => Some(source),
        }
    }
}

#[derive(Debug, Error)]
pub enum CountError {
    #[error("build claude token count request")]
    Build(#[source] BuildError),
    #[error("count claude input tokens")]
    Provider(#[source] ProviderError),
    #[error("count tokens: claude response is invalid")]
    InvalidCount,
}
