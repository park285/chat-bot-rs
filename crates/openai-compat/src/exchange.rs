use std::num::NonZeroUsize;
use std::time::{Duration, SystemTime};

use chatbot_platform::sse::Event;
use reqwest::{RequestBuilder, Response};
use serde::Deserialize;

use super::error::{Error, Malformed};
use super::stream::parse;
use super::wire::{Object, Text};
use chatbot_provider::ai::StatusError;
use chatbot_provider::ai::attempt::{Probe, retry_after};
use chatbot_provider::ai::exchange::{
    EventStream, StreamError, StreamLimits, read_limited, transport_error,
};

pub const ERROR_BODY_LIMIT: usize = 64 << 10;
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_ID: &str = "x-request-id";
const STREAM_LIMITS: StreamLimits = StreamLimits {
    total_bytes: 64 << 20,
    event_bytes: NonZeroUsize::new(10 << 20).expect("event bytes"),
};

pub struct Rejection {
    pub status: StatusError,
    pub detail: ErrorFields,
}

#[derive(Debug, Default, Deserialize)]
pub struct ErrorFields {
    #[serde(default)]
    pub code: Text,
    #[serde(rename = "type", default)]
    pub kind: Text,
    #[serde(default)]
    pub param: Text,
    #[serde(default)]
    pub moderation_details: Object<ModerationDetails>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ModerationDetails {
    #[serde(default)]
    pub moderation_stage: Text,
    #[serde(default)]
    pub categories: super::wire::List<Text>,
}

#[derive(Default, Deserialize)]
struct ErrorEnvelope {
    #[serde(default)]
    error: Object<ErrorFields>,
}

pub fn transport(operation: &'static str, error: &reqwest::Error) -> Error {
    Error::Transport(transport_error(operation, error))
}

pub async fn send(
    request: RequestBuilder,
    operation: &'static str,
    probe: &Probe,
    error_limit: usize,
) -> Result<Result<Response, Rejection>, Error> {
    let response = request
        .send()
        .await
        .map_err(|error| transport(operation, &error))?;
    let status = response.status().as_u16();
    probe.headers(status);
    if status == 200 {
        return Ok(Ok(response));
    }
    Ok(Err(reject(response, operation, error_limit).await))
}

async fn reject(mut response: Response, operation: &'static str, limit: usize) -> Rejection {
    let non_empty = |value: &str| (!value.is_empty()).then(|| value.to_owned());
    let mut status = StatusError::new(operation, response.status().as_u16());
    status.retry_after = retry_after(response.headers(), SystemTime::now());
    if let Some(id) = response
        .headers()
        .get(REQUEST_ID)
        .and_then(|value| value.to_str().ok())
    {
        status.request_id = non_empty(id);
    }
    let body = tokio::time::timeout(ERROR_BODY_TIMEOUT, read_limited(&mut response, limit, None))
        .await
        .ok()
        .and_then(Result::ok);
    let detail = body.as_deref().and_then(error_fields).unwrap_or_default();
    status.code = non_empty(detail.code.as_str());
    status.error_type = non_empty(detail.kind.as_str());
    status.param = non_empty(detail.param.as_str());
    Rejection { status, detail }
}

pub fn error_fields(body: &[u8]) -> Option<ErrorFields> {
    parse::<ErrorEnvelope>(body)?.error.0
}

pub fn log_refusal(event: &'static str, code: &str, detail: Option<&ErrorFields>) {
    let moderation = detail.and_then(|detail| detail.moderation_details.0.as_ref());
    let stage = moderation.map_or("", |details| details.moderation_stage.as_str().trim());
    let categories = moderation
        .and_then(|details| details.categories.0.as_deref())
        .unwrap_or_default()
        .iter()
        .map(Text::as_str)
        .collect::<Vec<_>>()
        .join(",");
    tracing::warn!(code, moderation_stage = stage, categories, "{event}");
}

pub struct Events<'a> {
    stream: EventStream,
    operation: &'static str,
    probe: &'a Probe,
}

impl<'a> Events<'a> {
    pub const fn new(response: Response, operation: &'static str, probe: &'a Probe) -> Self {
        Self {
            stream: EventStream::new(response, STREAM_LIMITS),
            operation,
            probe,
        }
    }

    pub async fn next(&mut self) -> Result<Option<Event>, Error> {
        match self.stream.next().await {
            Ok(Some(event)) => {
                self.probe.first_event();
                Ok(Some(event))
            }
            Ok(None) => Ok(None),
            Err(StreamError::Frame(_) | StreamError::TooLarge) => {
                Err(Error::Malformed(Malformed::EventTooLarge))
            }
            Err(StreamError::Transport(error)) => Err(transport(self.operation, &error)),
        }
    }
}
