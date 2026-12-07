use std::fmt;
use std::io;

use reqwest::StatusCode;

use super::MAX_RESPONSE_BYTES;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("hangang client timeout must be > 0")]
    Timeout,
    #[error("build hangang http client")]
    Http(#[source] reqwest::Error),
}

#[derive(Debug)]
pub enum FetchError {
    Build(reqwest::Error),
    Execute(reqwest::Error),
    ReadBody(reqwest::Error),
    BodyTooLarge,
    UnexpectedStatus(StatusCode),
    Decode(serde_json::Error),
    ApiStatus(String),
    EmptyStations,
}

impl fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApiStatus(status) => write!(formatter, "hangang api status {status:?}"),
            Self::EmptyStations => formatter.write_str("hangang api returned empty stations"),
            request => write!(
                formatter,
                "fetch hangang temperature: {}",
                RequestDisplay(request)
            ),
        }
    }
}

struct RequestDisplay<'a>(&'a FetchError);

impl fmt::Display for RequestDisplay<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            FetchError::Build(_) => formatter.write_str("build request"),
            FetchError::Execute(_) => formatter.write_str("execute request"),
            FetchError::ReadBody(_) => formatter.write_str("read response body"),
            FetchError::BodyTooLarge => write!(
                formatter,
                "read response body: httputil: response body exceeds limit: max_bytes={MAX_RESPONSE_BYTES}"
            ),
            FetchError::UnexpectedStatus(status) => write!(formatter, "unexpected status {status}"),
            FetchError::Decode(_) => formatter.write_str("decode response json"),
            FetchError::ApiStatus(_) | FetchError::EmptyStations => Ok(()),
        }
    }
}

impl std::error::Error for FetchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Build(error) | Self::Execute(error) | Self::ReadBody(error) => Some(error),
            Self::Decode(error) => Some(error),
            Self::BodyTooLarge
            | Self::UnexpectedStatus(_)
            | Self::ApiStatus(_)
            | Self::EmptyStations => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("fetch hangang report")]
pub struct ReportError(#[source] pub FetchError);

#[derive(Debug, thiserror::Error)]
pub enum CommentsError {
    #[error("read hangang comments file")]
    Read(#[source] io::Error),
    #[error("unmarshal hangang comments")]
    Decode(#[source] yaml_serde::Error),
    #[error("load hangang comments from path: unmarshal hangang comments")]
    LoadPath(#[source] yaml_serde::Error),
}
