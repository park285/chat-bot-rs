use std::error::Error as StdError;
use std::fmt;

use chatbot_observability::analytics::Usage;
use chatbot_platform::jsonstrict::JsonObject;
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde::Deserialize;

use super::{OPERATION, Progress};
use crate::ai::attempt::Probe;
use crate::ai::exchange::media;
use crate::ai::exchange::{self, EventStream, nullable, strict_json, transport_error};
use crate::ai::{Failure, TransportError};

const MAX_PROVIDER_TOKEN_CHARS: usize = 64;
const TEXT_DELTA: &str = "text_delta";

#[derive(Debug, Default)]
pub struct Decoded {
    pub stop_reason: String,
    pub blocks: Vec<Block>,
    pub usage: UsageState,
    final_usage: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Block {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(rename = "tool_use_id", default, deserialize_with = "nullable")]
    _tool_use_id: String,
    #[serde(default)]
    pub content: serde_json::Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageState {
    input: Option<i64>,
    output: Option<i64>,
    cached: i64,
    write: i64,
    web_search_requests: Option<i64>,
}

impl UsageState {
    pub const fn web_search_requests(&self) -> Option<i64> {
        self.web_search_requests
    }

    pub const fn analytics(&self) -> Usage {
        let (Some(input), Some(output)) = (self.input, self.output) else {
            return Usage {
                reported: false,
                input: 0,
                output: 0,
                cached_input: 0,
                cache_write: 0,
                reasoning_output: 0,
            };
        };
        Usage {
            reported: true,
            input: input.wrapping_add(self.cached).wrapping_add(self.write),
            output,
            cached_input: self.cached,
            cache_write: self.write,
            reasoning_output: 0,
        }
    }

    fn replace(wire: Option<JsonObject<UsageWire>>) -> Self {
        let mut state = Self::default();
        if let Some(JsonObject(wire)) = wire {
            state.merge(wire);
        }
        state
    }

    fn merge(&mut self, wire: UsageWire) {
        self.input = wire.input_tokens.or(self.input);
        self.output = wire.output_tokens.or(self.output);
        self.cached = wire.cache_read_input_tokens.unwrap_or(self.cached);
        self.write = wire.cache_creation_input_tokens.unwrap_or(self.write);
        if let Some(JsonObject(tools)) = wire.server_tool_use {
            self.web_search_requests = tools.web_search_requests;
        }
    }
}

#[derive(Deserialize)]
struct UsageWire {
    #[serde(default)]
    input_tokens: Option<i64>,
    #[serde(default)]
    output_tokens: Option<i64>,
    #[serde(default)]
    cache_read_input_tokens: Option<i64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<i64>,
    #[serde(default)]
    server_tool_use: Option<JsonObject<ServerToolUse>>,
}

#[derive(Deserialize)]
struct ServerToolUse {
    #[serde(default)]
    web_search_requests: Option<i64>,
}

#[derive(Deserialize)]
struct WireEvent {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default)]
    index: Option<i64>,
    #[serde(default)]
    message: Option<JsonObject<WireMessage>>,
    #[serde(default)]
    content_block: Option<JsonObject<Block>>,
    #[serde(default)]
    delta: Option<JsonObject<WireDelta>>,
    #[serde(default)]
    usage: Option<JsonObject<UsageWire>>,
    #[serde(default)]
    error: Option<JsonObject<WireError>>,
}

#[derive(Deserialize)]
struct WireMessage {
    #[serde(rename = "stop_reason", default, deserialize_with = "nullable")]
    _stop_reason: String,
    #[serde(rename = "content", default, deserialize_with = "nullable")]
    _content: Vec<Option<JsonObject<Block>>>,
    #[serde(default)]
    usage: Option<JsonObject<UsageWire>>,
}

#[derive(Deserialize)]
struct WireDelta {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    text: String,
    #[serde(default, deserialize_with = "nullable")]
    stop_reason: String,
}

#[derive(Deserialize)]
struct WireError {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    kind: String,
}

#[derive(Deserialize)]
struct StatusEnvelope {
    #[serde(default)]
    error: Option<JsonObject<WireError>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    TooLarge,
    Transport(TransportError),
    Decode,
    MessageWithoutBody,
    BlockOutOfOrder,
    DeltaWithoutBlock,
    Failed(String),
    Incomplete,
}

impl fmt::Display for StreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => formatter.write_str("anthropic messages response body exceeds limit"),
            Self::Transport(_) => formatter.write_str("scan anthropic messages stream"),
            Self::Decode => formatter.write_str("decode anthropic messages stream event"),
            Self::MessageWithoutBody => formatter.write_str("message_start without message"),
            Self::BlockOutOfOrder => formatter.write_str("content_block_start out of order"),
            Self::DeltaWithoutBlock => {
                formatter.write_str("content_block_delta without open block")
            }
            Self::Failed(kind) => {
                write!(formatter, "anthropic messages stream error type={kind}")
            }
            Self::Incomplete => {
                formatter.write_str("anthropic messages stream ended before message_stop")
            }
        }
    }
}

impl StdError for StreamError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::TooLarge => None,
            Self::Transport(source) => Some(source),
            Self::Decode
            | Self::MessageWithoutBody
            | Self::BlockOutOfOrder
            | Self::DeltaWithoutBlock => Some(&Failure::MalformedProviderEnvelope),
            Self::Failed(_) => Some(&Failure::StreamFailed),
            Self::Incomplete => Some(&Failure::StreamIncomplete),
        }
    }
}

pub fn is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .is_some_and(|value| media::is_event_stream(&String::from_utf8_lossy(value.as_bytes())))
}

pub fn error_type(raw: &[u8]) -> Option<String> {
    strict_json::<StatusEnvelope>(raw)
        .ok()
        .flatten()
        .and_then(|envelope| envelope.error)
        .map(|JsonObject(error)| error.kind)
        .filter(|kind| !kind.is_empty())
}

pub fn provider_token(value: &str) -> String {
    value
        .trim()
        .chars()
        .take(MAX_PROVIDER_TOKEN_CHARS)
        .collect()
}

pub async fn read(
    mut events: EventStream,
    progress: &mut Progress,
    probe: &Probe,
) -> Result<(), StreamError> {
    let result = read_events(&mut events, progress, probe).await;
    if result.is_err() && !progress.decoded.final_usage {
        progress.decoded.usage = UsageState::default();
    }
    result
}

async fn read_events(
    events: &mut EventStream,
    progress: &mut Progress,
    probe: &Probe,
) -> Result<(), StreamError> {
    loop {
        let event = match events.next().await {
            Ok(Some(event)) => event,
            Ok(None) => return Err(StreamError::Incomplete),
            Err(exchange::StreamError::Transport(error)) => {
                return Err(StreamError::Transport(transport_error(OPERATION, &error)));
            }
            Err(exchange::StreamError::TooLarge | exchange::StreamError::Frame(_)) => {
                return Err(StreamError::TooLarge);
            }
        };
        if progress.decoded.apply(&event.data, probe)? {
            return Ok(());
        }
        if progress.decoded.final_usage {
            progress.record();
        }
    }
}

impl Decoded {
    pub fn apply(&mut self, data: &[u8], probe: &Probe) -> Result<bool, StreamError> {
        let Some(event) = strict_json::<WireEvent>(data).map_err(|_| StreamError::Decode)? else {
            return Ok(false);
        };
        if let Some(JsonObject(error)) = event.error {
            return Err(StreamError::Failed(provider_token(&error.kind)));
        }
        match event.kind.as_str() {
            "message_start" => {
                let Some(JsonObject(message)) = event.message else {
                    return Err(StreamError::MessageWithoutBody);
                };
                self.usage = UsageState::replace(message.usage);
                probe.first_event();
            }
            "content_block_start" => self.start_block(event.index, event.content_block)?,
            "content_block_delta" => self.append_delta(event.index, event.delta)?,
            "message_delta" => self.finish_message(event.delta, event.usage),
            "message_stop" => return Ok(true),
            _ => {}
        }
        Ok(false)
    }

    fn start_block(
        &mut self,
        index: Option<i64>,
        block: Option<JsonObject<Block>>,
    ) -> Result<(), StreamError> {
        match (index, block) {
            (Some(index), Some(JsonObject(block)))
                if usize::try_from(index).is_ok_and(|index| index == self.blocks.len()) =>
            {
                self.blocks.push(block);
                Ok(())
            }
            _ => Err(StreamError::BlockOutOfOrder),
        }
    }

    fn append_delta(
        &mut self,
        index: Option<i64>,
        delta: Option<JsonObject<WireDelta>>,
    ) -> Result<(), StreamError> {
        let block = index
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| self.blocks.get_mut(index));
        let (Some(JsonObject(delta)), Some(block)) = (delta, block) else {
            return Err(StreamError::DeltaWithoutBlock);
        };
        if delta.kind == TEXT_DELTA {
            block.text.push_str(&delta.text);
        }
        Ok(())
    }

    fn finish_message(
        &mut self,
        delta: Option<JsonObject<WireDelta>>,
        usage: Option<JsonObject<UsageWire>>,
    ) {
        if let Some(JsonObject(delta)) = delta
            && !delta.stop_reason.is_empty()
        {
            self.stop_reason = delta.stop_reason;
        }
        if let Some(JsonObject(usage)) = usage {
            self.usage.merge(usage);
            self.final_usage = true;
        }
    }
}
