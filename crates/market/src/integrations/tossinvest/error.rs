use std::fmt;

use reqwest::StatusCode;

use super::limiter::Throttled;

pub(super) const MAX_RESPONSE_BYTES: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    BadRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    RateLimited,
    Provider,
}

impl ErrorKind {
    pub const fn for_status(status: StatusCode) -> Self {
        match status {
            StatusCode::BAD_REQUEST => Self::BadRequest,
            StatusCode::UNAUTHORIZED => Self::Unauthorized,
            StatusCode::FORBIDDEN => Self::Forbidden,
            StatusCode::NOT_FOUND => Self::NotFound,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
            _ => Self::Provider,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "bad_request",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::RateLimited => "rate_limited",
            Self::Provider => "provider_error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub operation: &'static str,
    pub kind: ErrorKind,
    pub status: StatusCode,
    pub code: Option<String>,
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "tossinvest {} failed: status={} kind={}",
            self.operation,
            self.status.as_u16(),
            self.kind.as_str()
        )?;
        match self.code.as_deref().filter(|code| !code.is_empty()) {
            None => Ok(()),
            Some(code) => write!(formatter, " code={code}"),
        }
    }
}

impl std::error::Error for ApiError {}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("tossinvest client credentials are required")]
    MissingCredentials,
    #[error("tossinvest base URL is invalid")]
    InvalidBaseUrl,
    #[error("tossinvest client timeout must be > 0")]
    Timeout,
    #[error("build tossinvest http client")]
    Http(#[source] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("wait for tossinvest API rate limit")]
    Throttled(#[source] Throttled),
    #[error("build tossinvest request")]
    Build(#[source] reqwest::Error),
    #[error("execute tossinvest request")]
    Execute(#[source] reqwest::Error),
    #[error("read tossinvest response")]
    ReadBody(#[source] reqwest::Error),
    #[error("read tossinvest response: body exceeds {MAX_RESPONSE_BYTES} bytes")]
    BodyTooLarge,
    #[error("read tossinvest response: unsupported content encoding {0:?}")]
    UnsupportedEncoding(String),
}

#[derive(Debug)]
pub enum DecodeError {
    Json(serde_json::Error),
    MissingResult,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => error.fmt(formatter),
            Self::MissingResult => formatter.write_str("result is missing"),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => std::error::Error::source(error),
            Self::MissingResult => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("execute oauth2 token request")]
    Transport(#[source] TransportError),
    #[error("oauth2 token request failed")]
    Api(#[source] ApiError),
    #[error("decode oauth2 token response")]
    Decode(#[source] serde_json::Error),
    #[error("validate oauth2 token response: {0}")]
    Invalid(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidRequest {
    SymbolCount,
    Symbol,
    CandleCount,
    Before,
}

impl fmt::Display for InvalidRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::SymbolCount => "symbol count is outside 1..200",
            Self::Symbol => "symbol is invalid",
            Self::CandleCount => "candle count is outside 1..200",
            Self::Before => "candle cursor is not an RFC 3339 instant",
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid tossinvest request: {0}")]
    Invalid(InvalidRequest),
    #[error("authorize {operation} request")]
    Token {
        operation: &'static str,
        #[source]
        source: TokenError,
    },
    #[error("execute {operation} request")]
    Transport {
        operation: &'static str,
        #[source]
        source: TransportError,
    },
    #[error("{} request failed", .0.operation)]
    Api(#[source] ApiError),
    #[error("decode {operation} success response")]
    Decode {
        operation: &'static str,
        #[source]
        source: DecodeError,
    },
    #[error("validate {operation} result: {reason}")]
    Validate {
        operation: &'static str,
        reason: &'static str,
    },
}

impl Error {
    pub const fn api_error(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error)
            | Self::Token {
                source: TokenError::Api(error),
                ..
            } => Some(error),
            _ => None,
        }
    }

    pub const fn throttled(&self) -> Option<Throttled> {
        match self {
            Self::Transport {
                source: TransportError::Throttled(throttled),
                ..
            }
            | Self::Token {
                source: TokenError::Transport(TransportError::Throttled(throttled)),
                ..
            } => Some(*throttled),
            _ => None,
        }
    }
}
