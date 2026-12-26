use chatbot_platform::numeric::truncate_i64;
use serde_json::{Map, Value};
use thiserror::Error;

use super::Progress;
use chatbot_provider::ai::attempt::Probe;
use chatbot_provider::ai::exchange::{EventStream, StreamError};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub model: String,
    pub content: Vec<Block>,
    pub stop_reason: String,
    pub stop_details: Value,
    pub usage: Usage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub web_search_requests: i64,
    pub thinking: i64,
    pub original_input: chatbot_provider::ai::InputAccounting,
    pub input_reported: bool,
    pub output_reported: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub kind: String,
    pub raw: Map<String, Value>,
    text: String,
    thinking: String,
    signature: String,
    input: Option<String>,
    citations: Vec<Option<Value>>,
    dirty: bool,
}

impl Block {
    fn decode(raw: Map<String, Value>) -> Self {
        Self {
            kind: text_of(&raw, "type").to_owned(),
            text: text_of(&raw, "text").to_owned(),
            thinking: text_of(&raw, "thinking").to_owned(),
            signature: text_of(&raw, "signature").to_owned(),
            input: raw
                .get("input")
                .filter(|input| !input.is_null())
                .map(Value::to_string),
            citations: raw
                .get("citations")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |citations| {
                    citations.iter().cloned().map(Some).collect()
                }),
            raw,
            dirty: false,
        }
    }

    fn refresh(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        for (name, value) in [
            ("text", &self.text),
            ("thinking", &self.thinking),
            ("signature", &self.signature),
        ] {
            if !value.is_empty() {
                self.raw
                    .insert(name.to_owned(), Value::String(value.clone()));
            }
        }
        if let Some(input) = &self.input {
            match serde_json::from_str::<Value>(input) {
                Ok(value) => {
                    self.raw.insert("input".to_owned(), value);
                }
                Err(_) if !input.is_empty() => {
                    self.input = Some("{}".to_owned());
                    self.dirty = true;
                }
                Err(_) => {}
            }
        }
        if !self.citations.is_empty() {
            let citations = self.citations.iter().flatten().cloned().collect();
            self.raw
                .insert("citations".to_owned(), Value::Array(citations));
        }
    }

    fn delta(&mut self, delta: &Map<String, Value>) {
        match text_of(delta, "type") {
            "text_delta" => self.text.push_str(text_of(delta, "text")),
            "input_json_delta" => self.append_input(text_of(delta, "partial_json")),
            "thinking_delta" => self.thinking.push_str(text_of(delta, "thinking")),
            "signature_delta" => self.signature.push_str(text_of(delta, "signature")),
            "citations_delta" => self.citations.push(delta.get("citation").cloned()),
            _ => return,
        }
        self.dirty = true;
    }

    fn append_input(&mut self, partial: &str) {
        if partial.is_empty() {
            return;
        }
        match &mut self.input {
            Some(input) if input != "{}" => input.push_str(partial),
            slot => *slot = Some(partial.to_owned()),
        }
    }
}

pub fn text_of<'a>(members: &'a Map<String, Value>, name: &str) -> &'a str {
    members
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn integer(members: &Map<String, Value>, name: &str) -> Option<i64> {
    members.get(name).and_then(lenient_integer)
}

pub fn lenient_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().and_then(truncate_i64)),
        Value::String(text) => text
            .parse()
            .ok()
            .or_else(|| text.parse().ok().and_then(truncate_i64)),
        _ => None,
    }
}

fn object<'a>(members: &'a Map<String, Value>, name: &str) -> Option<&'a Map<String, Value>> {
    members.get(name).and_then(Value::as_object)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AccumulateError {
    #[error("content block started out of order")]
    BlockOrder,
    #[error("content block index is out of range")]
    BlockIndex,
}

#[derive(Debug)]
pub enum StreamFailure {
    Stream(StreamError),
    Event,
    ErrorEvent(Vec<u8>),
    Accumulate(AccumulateError),
}

impl Message {
    pub fn accumulate(&mut self, event: &Map<String, Value>) -> Result<(), AccumulateError> {
        match text_of(event, "type") {
            "message_start" => *self = decode_message(object(event, "message")),
            "message_delta" => self.apply_delta(event),
            "content_block_start" => self.start_block(event)?,
            "content_block_delta" => {
                let index = self.block_index(event)?;
                if let Some(delta) = object(event, "delta") {
                    self.content[index].delta(delta);
                }
            }
            "content_block_stop" => {
                let index = self.block_index(event)?;
                self.content[index].refresh();
            }
            "message_stop" => self.content.iter_mut().for_each(Block::refresh),
            _ => {}
        }
        Ok(())
    }

    fn apply_delta(&mut self, event: &Map<String, Value>) {
        let empty = Map::new();
        let delta = object(event, "delta").unwrap_or(&empty);
        text_of(delta, "stop_reason").clone_into(&mut self.stop_reason);
        self.stop_details = delta.get("stop_details").cloned().unwrap_or_default();
        let usage = object(event, "usage").unwrap_or(&empty);
        if let Some(output) = integer(usage, "output_tokens") {
            self.usage.output = output;
            self.usage.output_reported = true;
        }
        if let Some(input) = integer(usage, "input_tokens") {
            self.usage.input = input;
            self.usage.input_reported = true;
        }
        for (name, slot) in [
            (
                "cache_creation_input_tokens",
                &mut self.usage.cache_creation,
            ),
            ("cache_read_input_tokens", &mut self.usage.cache_read),
        ] {
            if let Some(value) = integer(usage, name) {
                *slot = value;
            }
        }
        if let Some(server) = object(usage, "server_tool_use") {
            self.usage.web_search_requests =
                integer(server, "web_search_requests").unwrap_or_default();
        }
        if let Some(details) = object(usage, "output_tokens_details") {
            self.usage.thinking = integer(details, "thinking_tokens").unwrap_or_default();
        }
    }

    fn start_block(&mut self, event: &Map<String, Value>) -> Result<(), AccumulateError> {
        if integer(event, "index").unwrap_or_default()
            != i64::try_from(self.content.len()).unwrap_or(i64::MAX)
        {
            return Err(AccumulateError::BlockOrder);
        }
        let raw = object(event, "content_block").cloned().unwrap_or_default();
        self.content.push(Block::decode(raw));
        Ok(())
    }

    fn block_index(&self, event: &Map<String, Value>) -> Result<usize, AccumulateError> {
        integer(event, "index")
            .unwrap_or_default()
            .try_into()
            .ok()
            .filter(|index| *index < self.content.len())
            .ok_or(AccumulateError::BlockIndex)
    }
}

fn decode_message(message: Option<&Map<String, Value>>) -> Message {
    let empty = Map::new();
    let message = message.unwrap_or(&empty);
    let usage = object(message, "usage").unwrap_or(&empty);
    let input = integer(usage, "input_tokens");
    let output = integer(usage, "output_tokens");
    Message {
        model: text_of(message, "model").to_owned(),
        content: message
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|block| Block::decode(block.as_object().cloned().unwrap_or_default()))
            .collect(),
        stop_reason: text_of(message, "stop_reason").to_owned(),
        stop_details: message.get("stop_details").cloned().unwrap_or_default(),
        usage: Usage {
            input: input.unwrap_or_default(),
            output: output.unwrap_or_default(),
            cache_read: integer(usage, "cache_read_input_tokens").unwrap_or_default(),
            cache_creation: integer(usage, "cache_creation_input_tokens").unwrap_or_default(),
            web_search_requests: object(usage, "server_tool_use")
                .and_then(|server| integer(server, "web_search_requests"))
                .unwrap_or_default(),
            thinking: object(usage, "output_tokens_details")
                .and_then(|details| integer(details, "thinking_tokens"))
                .unwrap_or_default(),
            original_input: chatbot_provider::ai::InputAccounting::Unspecified,
            input_reported: input.is_some(),
            output_reported: output.is_some(),
        },
    }
}

pub async fn read(
    events: &mut EventStream,
    progress: &mut Progress,
    probe: &Probe,
) -> Result<(), StreamFailure> {
    while let Some(event) = events.next().await.map_err(StreamFailure::Stream)? {
        match event.event_type.as_slice() {
            b"" | b"ping" => continue,
            b"error" => return Err(StreamFailure::ErrorEvent(event.data)),
            _ if event.data.is_empty() => continue,
            _ => {}
        }
        let decoded: Value =
            serde_json::from_slice(&event.data).map_err(|_| StreamFailure::Event)?;
        let Value::Object(event) = decoded else {
            continue;
        };
        if text_of(&event, "type") == "message_start" {
            probe.first_event();
        }
        progress
            .message
            .accumulate(&event)
            .map_err(StreamFailure::Accumulate)?;
        progress.record();
    }
    Ok(())
}
