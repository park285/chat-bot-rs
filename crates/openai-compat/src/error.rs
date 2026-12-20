use std::error::Error as StdError;
use std::fmt;

use chatbot_provider::ai::llm::{OutputError, SequenceError};
use chatbot_provider::ai::{DeadlineExceeded, Failure, StatusError, TransportError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    VideoInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidRequest {
    EmptyPrompt,
    EditImageCount,
    EditModelEmpty,
    EditMediaType,
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Malformed {
    Event,
    EventOrder,
    EventTooLarge,
    Completed,
    Delta,
    Image,
    MissingSearchOutput,
    MediaType,
    TokenCount,
}

#[derive(Debug)]
pub enum Error {
    Unsupported(Unsupported),
    InvalidRequest(InvalidRequest),
    Instructions(SequenceError),
    Status(Box<StatusError>),
    Refused(Option<Box<StatusError>>),
    InputTokenCountUnavailable(Box<StatusError>),
    Transport(TransportError),
    StreamFailed(String),
    Malformed(Malformed),
    OutputTooLarge,
    StreamIncomplete,
    Output(OutputError),
    NoImage,
    ImageStreamIncomplete,
    WebSearchNotObserved,
    BreakerOpen,
    BreakerOpenAfterAttempt,
    Deadline,
}

impl Error {
    pub const fn failure(&self) -> Option<Failure> {
        match self {
            Self::Unsupported(Unsupported::VideoInput) => Some(Failure::VideoInputUnsupported),
            Self::Refused(_) => Some(Failure::ImageGenerationRefused),
            Self::InputTokenCountUnavailable(_) => Some(Failure::InputTokenCountUnsupported),
            Self::StreamFailed(_) => Some(Failure::StreamFailed),
            Self::Malformed(_) => Some(Failure::MalformedProviderEnvelope),
            Self::OutputTooLarge => Some(Failure::ResponseOutputTooLarge),
            Self::StreamIncomplete => Some(Failure::StreamIncomplete),
            Self::NoImage => Some(Failure::NoGeneratedImage),
            Self::ImageStreamIncomplete => Some(Failure::IncompleteImageStream),
            _ => None,
        }
    }

    pub const fn is_deadline(&self) -> bool {
        matches!(self, Self::Deadline)
    }
}

impl fmt::Display for InvalidRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyPrompt => "image generation prompt is empty",
            Self::EditImageCount => "image edit requires exactly one in-memory input image",
            Self::EditModelEmpty => "image edit model is empty",
            Self::EditMediaType => "input image media type is unsupported",
            Self::Body => "request body could not be encoded",
        })
    }
}

impl fmt::Display for Malformed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Event => "decode response stream event",
            Self::EventOrder => "response stream event order",
            Self::EventTooLarge => "buffer sse event",
            Self::Completed => "validate response.completed",
            Self::Delta => "decode output_text.delta",
            Self::Image => "decode generated image",
            Self::MissingSearchOutput => {
                "missing canonical response.completed output after web search"
            }
            Self::MediaType => "response is not text/event-stream",
            Self::TokenCount => "decode input token response",
        })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(Unsupported::VideoInput) => {
                formatter.write_str("build openaicompat request")
            }
            Self::InvalidRequest(invalid) => invalid.fmt(formatter),
            Self::Instructions(_) => formatter.write_str("adapt instruction messages"),
            Self::Status(_) => formatter.write_str("openaicompat request failed"),
            Self::Refused(Some(_)) => Failure::ImageGenerationRefused.fmt(formatter),
            Self::Refused(None) => formatter.write_str("openaicompat image generation"),
            Self::InputTokenCountUnavailable(_) => {
                Failure::InputTokenCountUnsupported.fmt(formatter)
            }
            Self::Transport(_) => formatter.write_str("send openaicompat request"),
            Self::StreamFailed(description) => {
                write!(formatter, "openaicompat stream error: {description}")
            }
            Self::Malformed(reason) => write!(formatter, "{reason}"),
            Self::Output(_) => formatter.write_str("read openaicompat output"),
            Self::WebSearchNotObserved => {
                formatter.write_str("openaicompat required web_search was not observed")
            }
            Self::BreakerOpen | Self::BreakerOpenAfterAttempt => {
                formatter.write_str("openaicompat response breaker open")
            }
            Self::Deadline => formatter.write_str("call provider"),
            Self::OutputTooLarge
            | Self::StreamIncomplete
            | Self::NoImage
            | Self::ImageStreamIncomplete => formatter.write_str("read openaicompat response"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Status(status)
            | Self::InputTokenCountUnavailable(status)
            | Self::Refused(Some(status)) => Some(&**status),
            Self::Transport(error) => Some(error),
            Self::Instructions(error) => Some(error),
            Self::Output(error) => Some(error),
            Self::Deadline => Some(&DeadlineExceeded),
            _ => self.failure().map(Failure::as_error),
        }
    }
}
