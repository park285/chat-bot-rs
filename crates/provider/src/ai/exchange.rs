#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
pub mod media;
#[cfg(test)]
mod tests;

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_observability::analytics::{Observation, Outcome, Recorder, Usage};
use chatbot_platform::jsonstrict::{self, JsonObject};
use chatbot_platform::sse::{self, Decoder, Event, Limits};
use reqwest::Response;
use serde::{Deserialize, Deserializer};
use thiserror::Error;

use crate::ai::attempt::{Abandonment, Probe, retry_after};
use crate::ai::{StatusError, TransportError};

const EVENT_TYPE_BYTES: NonZeroUsize = NonZeroUsize::new(64).expect("non-zero");
const EVENT_DATA_LINES: NonZeroUsize = NonZeroUsize::new(64).expect("non-zero");
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(5);

pub type SharedRecorder = Arc<dyn Recorder>;

pub fn status_error(operation: &str, response: &Response) -> StatusError {
    StatusError {
        retry_after: retry_after(response.headers(), SystemTime::now()),
        ..StatusError::new(operation, response.status().as_u16())
    }
}

pub fn transport_error(operation: &str, error: &reqwest::Error) -> TransportError {
    if error.is_connect() {
        TransportError::before_submission(operation, error.is_timeout())
    } else {
        TransportError::new(operation, error.is_timeout())
    }
}

pub fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

pub fn strict_json<'de, T: Deserialize<'de>>(
    raw: &'de [u8],
) -> Result<Option<T>, serde_json::Error> {
    jsonstrict::from_slice::<Option<JsonObject<T>>>(raw)
        .map(|value| value.map(|JsonObject(value)| value))
}

pub const fn outcome<T, E>(result: &Result<T, E>) -> Outcome {
    if result.is_ok() {
        Outcome::Succeeded
    } else {
        Outcome::Failed
    }
}

#[derive(Debug, Error)]
pub enum BodyError {
    #[error("response body exceeds limit")]
    TooLarge,
    #[error("read response body")]
    Transport(#[source] reqwest::Error),
}

pub async fn read_limited(
    response: &mut Response,
    limit: usize,
    probe: Option<&Probe>,
) -> Result<Vec<u8>, BodyError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(BodyError::Transport)? {
        if let Some(probe) = probe {
            probe.first_event();
        }
        if chunk.len() > limit - body.len() {
            return Err(BodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub async fn read_error_body(response: &mut Response, limit: usize) -> Option<Vec<u8>> {
    tokio::time::timeout(ERROR_BODY_TIMEOUT, read_limited(response, limit, None))
        .await
        .ok()?
        .ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamLimits {
    pub total_bytes: usize,
    pub event_bytes: NonZeroUsize,
}

#[derive(Debug, Error)]
pub enum StreamError {
    #[error("response stream exceeds limit")]
    TooLarge,
    #[error("response stream frame exceeds limit")]
    Frame(#[source] sse::Error),
    #[error("read response stream")]
    Transport(#[source] reqwest::Error),
}

pub struct EventStream {
    response: Response,
    decoder: Decoder,
    remaining: usize,
    overflow: bool,
    ended: bool,
    flush_tail: bool,
}

impl EventStream {
    pub const fn new(response: Response, limits: StreamLimits) -> Self {
        Self {
            response,
            decoder: Decoder::new(Limits::new(
                limits.event_bytes,
                EVENT_TYPE_BYTES,
                EVENT_DATA_LINES,
            )),
            remaining: limits.total_bytes,
            overflow: false,
            ended: false,
            flush_tail: true,
        }
    }

    #[must_use]
    pub const fn dropping_tail(mut self) -> Self {
        self.flush_tail = false;
        self
    }

    pub async fn next(&mut self) -> Result<Option<Event>, StreamError> {
        loop {
            if let Some(event) = self.decoder.next_event().map_err(StreamError::Frame)? {
                return Ok(Some(event));
            }
            if self.ended {
                return Ok(None);
            }
            self.pull().await?;
        }
    }

    async fn pull(&mut self) -> Result<(), StreamError> {
        if self.overflow {
            return Err(StreamError::TooLarge);
        }
        let Some(chunk) = self
            .response
            .chunk()
            .await
            .map_err(StreamError::Transport)?
        else {
            self.ended = true;
            if self.flush_tail {
                self.decoder.finish();
            }
            return Ok(());
        };
        let taken = chunk.len().min(self.remaining);
        self.overflow = taken < chunk.len();
        self.remaining -= taken;
        self.decoder.feed(&chunk[..taken]);
        Ok(())
    }
}

pub struct Meter {
    recorder: Option<SharedRecorder>,
    observation: Option<Observation>,
    usage: Usage,
    abandonment: Abandonment,
}

impl Meter {
    pub fn start(
        recorder: Option<&SharedRecorder>,
        observation: Observation,
        abandonment: Abandonment,
    ) -> Self {
        Self {
            recorder: recorder.cloned(),
            observation: Some(observation),
            usage: Usage::default(),
            abandonment,
        }
    }

    pub fn observe(&mut self, update: impl FnOnce(&mut Observation)) {
        if let Some(observation) = self.observation.as_mut() {
            update(observation);
        }
    }

    pub const fn set_usage(&mut self, usage: Usage) {
        self.usage = usage;
    }

    pub fn finish(mut self, outcome: Outcome) {
        self.record(outcome);
    }

    fn record(&mut self, outcome: Outcome) {
        if let (Some(recorder), Some(observation)) = (&self.recorder, self.observation.take()) {
            recorder.record(observation.finish(self.usage, outcome));
        }
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        let outcome = self.abandonment.outcome();
        self.record(outcome);
    }
}
