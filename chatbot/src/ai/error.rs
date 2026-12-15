use std::error::Error;
use std::fmt;
use std::iter;
use std::time::Duration;

const MAX_TOKEN_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Failure {
    NoGeneratedImage,
    ImageGenerationRefused,
    IncompleteImageStream,
    StreamIncomplete,
    StreamFailed,
    MalformedProviderEnvelope,
    ResponseOutputTooLarge,
    MalformedModelOutput,
    InputTokenCountUnsupported,
    VideoInputUnsupported,
    AgenticVideoUnsupported,
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoGeneratedImage => "provider image generation returned no image",
            Self::ImageGenerationRefused => "provider image generation refused",
            Self::IncompleteImageStream => "provider image generation stream did not complete",
            Self::StreamIncomplete => "provider response stream did not complete",
            Self::StreamFailed => "provider response stream reported failure",
            Self::MalformedProviderEnvelope => "provider response envelope is malformed",
            Self::ResponseOutputTooLarge => "provider response output exceeds configured limit",
            Self::MalformedModelOutput => "provider model output is malformed",
            Self::InputTokenCountUnsupported => "provider input token count unavailable",
            Self::VideoInputUnsupported => "provider does not support native video input",
            Self::AgenticVideoUnsupported => {
                "provider model does not support agentic video processing"
            }
        })
    }
}

impl Error for Failure {}

impl Failure {
    #[must_use]
    pub const fn as_error(self) -> &'static (dyn Error + 'static) {
        match self {
            Self::NoGeneratedImage => &Self::NoGeneratedImage,
            Self::ImageGenerationRefused => &Self::ImageGenerationRefused,
            Self::IncompleteImageStream => &Self::IncompleteImageStream,
            Self::StreamIncomplete => &Self::StreamIncomplete,
            Self::StreamFailed => &Self::StreamFailed,
            Self::MalformedProviderEnvelope => &Self::MalformedProviderEnvelope,
            Self::ResponseOutputTooLarge => &Self::ResponseOutputTooLarge,
            Self::MalformedModelOutput => &Self::MalformedModelOutput,
            Self::InputTokenCountUnsupported => &Self::InputTokenCountUnsupported,
            Self::VideoInputUnsupported => &Self::VideoInputUnsupported,
            Self::AgenticVideoUnsupported => &Self::AgenticVideoUnsupported,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusError {
    pub operation: String,
    pub status: u16,
    pub code: Option<String>,
    pub error_type: Option<String>,
    pub param: Option<String>,
    pub request_id: Option<String>,
    pub retry_after: Option<Duration>,
    pub failure: Option<Failure>,
}

impl StatusError {
    pub fn new(operation: impl Into<String>, status: u16) -> Self {
        Self {
            operation: operation.into(),
            status,
            code: None,
            error_type: None,
            param: None,
            request_id: None,
            retry_after: None,
            failure: None,
        }
    }

    pub(crate) const fn rejected(&self) -> bool {
        matches!(self.status, 400..=407 | 409..=498)
    }

    pub fn provider_code(&self) -> Option<&str> {
        self.code.as_deref().and_then(token)
    }
}

impl fmt::Display for StatusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} status {}", self.operation, self.status)?;
        for (name, value) in [
            ("type", self.error_type.as_deref()),
            ("code", self.code.as_deref()),
            ("param", self.param.as_deref()),
            ("request_id", self.request_id.as_deref()),
        ] {
            if let Some(value) = value.and_then(token) {
                write!(formatter, " {name}={value}")?;
            }
        }
        Ok(())
    }
}

impl Error for StatusError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.failure.map(Failure::as_error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportError {
    operation: String,
    timeout: bool,
    unsent: bool,
}

impl TransportError {
    pub fn new(operation: impl Into<String>, timeout: bool) -> Self {
        Self {
            operation: operation.into(),
            timeout,
            unsent: false,
        }
    }

    pub(crate) fn before_submission(operation: &str, timeout: bool) -> Self {
        Self {
            unsent: true,
            ..Self::new(operation, timeout)
        }
    }

    pub(crate) const fn unsent(&self) -> bool {
        self.unsent
    }

    pub const fn is_timeout(&self) -> bool {
        self.timeout
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} transport failed", self.operation)
    }
}

impl Error for TransportError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeadlineExceeded;

impl fmt::Display for DeadlineExceeded {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("deadline exceeded")
    }
}

impl Error for DeadlineExceeded {}

pub fn is_deadline_exceeded(error: &(dyn Error + 'static)) -> bool {
    cause::<DeadlineExceeded>(error).is_some()
}

pub fn provider_status<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a StatusError> {
    cause(error)
}

pub fn provider_failure(error: &(dyn Error + 'static)) -> Option<Failure> {
    cause::<Failure>(error).copied()
}

pub fn provider_transport<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a TransportError> {
    cause(error)
}

fn cause<'a, T: Error + 'static>(error: &'a (dyn Error + 'static)) -> Option<&'a T> {
    iter::successors(Some(error), |&current| current.source())
        .find_map(|current| current.downcast_ref::<T>())
}

fn token(value: &str) -> Option<&str> {
    let valid = !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-[]".contains(&byte));
    valid.then_some(value)
}
