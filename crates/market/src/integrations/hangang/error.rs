use std::{fmt, io};

use reqwest::StatusCode;

pub(super) const MAX_RESPONSE_BYTES: u64 = 2 << 20;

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
                fmt::from_fn(|formatter| request.stage(formatter))
            ),
        }
    }
}

impl FetchError {
    fn stage(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(_) => formatter.write_str("build request"),
            Self::Execute(_) => formatter.write_str("execute request"),
            Self::ReadBody(_) => formatter.write_str("read response body"),
            Self::BodyTooLarge => write!(
                formatter,
                "read response body: httputil: response body exceeds limit: max_bytes={MAX_RESPONSE_BYTES}"
            ),
            Self::UnexpectedStatus(status) => write!(formatter, "unexpected status {status}"),
            Self::Decode(_) => formatter.write_str("decode response json"),
            Self::ApiStatus(_) | Self::EmptyStations => Ok(()),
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
