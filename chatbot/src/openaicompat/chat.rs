#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::Preset;
use super::error::{Error, Malformed};
use super::meter::Receipt;
use super::payload::data_url;
use super::stream::{Bounded, code_from_error_value, format_failure, parse};
use super::text::validated;
use super::wire::{CheckedText, Count, List, Object, Text, deserialize_checked_text};
use crate::ai::{
    CompletionRequest, CompletionResult, InputImage, Message, ResponseFormat, Role, TokenUsage,
};

const DONE: &[u8] = b"[DONE]";
const STOP: &str = "stop";
const SCHEMA_HEADER: &str = "응답은 반드시 아래 JSON Schema를 만족하는 단일 json 객체만 출력한다. required 필드는 모두 채우고 enum·minLength·maxLength·maxItems·additionalProperties 제약을 그대로 지키며, minLength가 있는 문자열 필드를 빈 문자열로 두지 않는다. 설명, 마크다운, 코드 펜스를 덧붙이지 않는다.";

pub fn schema_messages(messages: Vec<Message>, format: Option<&ResponseFormat>) -> Vec<Message> {
    let Some(format) = format.filter(|format| !format.schema.is_empty()) else {
        return messages;
    };
    let schema = Value::Object(format.schema.clone()).to_string();
    let name = format.name.trim();
    let label = if name.is_empty() {
        "JSON Schema".to_owned()
    } else {
        format!("JSON Schema ({name})")
    };
    let block = format!("{SCHEMA_HEADER}\n{label}:\n{schema}");
    let mut messages = messages;
    if let Some(system) = messages
        .iter_mut()
        .rev()
        .find(|message| message.role == Role::System)
    {
        system.content = format!("{}\n\n{block}", system.content.trim_end_matches('\n'));
        return messages;
    }
    messages.insert(0, Message::new(Role::System, block));
    messages
}

pub fn body(preset: &Preset, request: &CompletionRequest) -> Result<Value, Error> {
    let messages = schema_messages(preset.adapt(request)?, request.response_format.as_ref());
    let mut body = Map::new();
    body.insert(
        "messages".into(),
        Value::Array(messages_json(&messages, &request.input_images)),
    );
    body.insert("model".into(), json!(preset.model(request)));
    body.insert("temperature".into(), json!(1));
    body.insert("stream".into(), json!(true));
    body.insert("stream_options".into(), json!({ "include_usage": true }));
    if let Some(effort) = preset.reasoning_effort(request) {
        body.insert("reasoning_effort".into(), json!(effort));
    }
    if request.response_format.is_some() {
        body.insert("response_format".into(), json!({ "type": "json_object" }));
    }
    Ok(Value::Object(body))
}

fn messages_json(messages: &[Message], images: &[InputImage]) -> Vec<Value> {
    let last_user = messages
        .iter()
        .rposition(|message| message.role == Role::User && !message.content.trim().is_empty());
    let mut out = Vec::with_capacity(messages.len() + 1);
    let mut attached = false;
    for (index, message) in messages.iter().enumerate() {
        let content = message.content.trim();
        if content.is_empty() {
            continue;
        }
        if !images.is_empty()
            && Some(index) == last_user
            && let Some(message) = user_with_images(content, images)
        {
            out.push(message);
            attached = true;
            continue;
        }
        let role = match message.role {
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::User | Role::Developer => "user",
        };
        out.push(json!({ "role": role, "content": content }));
    }
    if !attached && let Some(message) = user_with_images("", images) {
        out.push(message);
    }
    out
}

fn user_with_images(content: &str, images: &[InputImage]) -> Option<Value> {
    let mut parts = Vec::with_capacity(images.len() + 1);
    if !content.is_empty() {
        parts.push(json!({ "type": "text", "text": content }));
    }
    let before = parts.len();
    for image in images {
        let Some(url) = data_url(image) else {
            continue;
        };
        let mut image_url = Map::new();
        image_url.insert("url".into(), json!(url));
        let detail = image.detail.trim();
        if !detail.is_empty() {
            image_url.insert("detail".into(), json!(detail));
        }
        parts.push(json!({ "type": "image_url", "image_url": image_url }));
    }
    (parts.len() > before).then(|| json!({ "role": "user", "content": parts }))
}

pub fn estimate_input_tokens(preset: &Preset, request: &CompletionRequest) -> Result<u64, Error> {
    let messages = schema_messages(preset.adapt(request)?, request.response_format.as_ref());
    let mut total: u64 = 64;
    for message in &messages {
        let content = message.content.trim();
        if !content.is_empty() {
            let bytes = u64::try_from(content.len()).unwrap_or(u64::MAX);
            total = total.saturating_add(8).saturating_add(bytes);
        }
    }
    if request.response_format.is_some() {
        total += 128;
    }
    if request.reasoning_effort.is_some() {
        total += 16;
    }
    Ok(total)
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    id: Text,
    #[serde(default)]
    model: Text,
    #[serde(default)]
    choices: List<Object<Choice>>,
    #[serde(default)]
    usage: Object<Usage>,
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    code: CheckedText,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    index: Count,
    #[serde(default)]
    delta: Object<Delta>,
    #[serde(default)]
    finish_reason: Text,
}

#[derive(Deserialize)]
struct Delta {
    #[serde(default)]
    content: Text,
}

#[derive(Default, Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: Count,
    #[serde(default)]
    completion_tokens: Count,
    #[serde(default)]
    total_tokens: Count,
    #[serde(default)]
    prompt_tokens_details: Object<PromptDetails>,
    #[serde(default)]
    completion_tokens_details: Object<CompletionDetails>,
}

#[derive(Default, Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: Count,
}

#[derive(Default, Deserialize)]
struct CompletionDetails {
    #[serde(default)]
    reasoning_tokens: Count,
}

#[derive(Default)]
struct Counters([Option<i64>; 5]);

impl Counters {
    fn merge(&mut self, usage: &Usage) -> Result<(), Error> {
        let prompt = usage.prompt_tokens_details.0.as_ref();
        let completion = usage.completion_tokens_details.0.as_ref();
        let incoming = [
            usage.prompt_tokens.0,
            usage.completion_tokens.0,
            usage.total_tokens.0,
            prompt.and_then(|details| details.cached_tokens.0),
            completion.and_then(|details| details.reasoning_tokens.0),
        ];
        let mut next = self.0;
        for (slot, value) in next.iter_mut().zip(incoming) {
            let Some(value) = value else {
                continue;
            };
            if slot.is_some_and(|existing| existing != value) {
                return Err(Error::Malformed(Malformed::Chunk));
            }
            *slot = Some(value);
        }
        self.0 = next;
        Ok(())
    }

    fn usage(&self) -> TokenUsage {
        let [input, output, total, cached_input, reasoning_output] =
            self.0.map(Option::unwrap_or_default);
        TokenUsage {
            input,
            output,
            total,
            cached_input,
            reasoning_output,
            ..TokenUsage::default()
        }
    }

    const fn reported(&self) -> bool {
        self.0[0].is_some() && self.0[1].is_some()
    }
}

pub struct ChatStream<'r> {
    receipt: &'r mut Receipt,
    requested_model: String,
    id: Option<String>,
    text: Bounded,
    choices: usize,
    finish_reason: String,
    finished: bool,
    counters: Counters,
}

impl<'r> ChatStream<'r> {
    pub fn new(receipt: &'r mut Receipt) -> Self {
        let requested_model = receipt.model.clone();
        Self {
            receipt,
            requested_model,
            id: None,
            text: Bounded::default(),
            choices: 0,
            finish_reason: String::new(),
            finished: false,
            counters: Counters::default(),
        }
    }

    pub fn accept(&mut self, data: &[u8]) -> Result<bool, Error> {
        if data.starts_with(DONE) {
            return Ok(true);
        }
        let chunk = parse::<Chunk>(data).ok_or(Error::Malformed(Malformed::Chunk))?;
        if let Some(error) = chunk.error.as_ref() {
            let code = code_from_error_value(chunk.code.as_str(), Some(error));
            return Err(Error::StreamFailed(format_failure(
                "error",
                code.as_deref(),
            )));
        }
        if chunk.code.is_invalid() {
            return Err(Error::Malformed(Malformed::Chunk));
        }
        self.add(&chunk)?;
        self.capture(&chunk);
        Ok(false)
    }

    fn add(&mut self, chunk: &Chunk) -> Result<(), Error> {
        let choices = chunk.choices.0.as_deref().unwrap_or_default();
        let choice = match choices {
            [] => None,
            [Object(Some(choice))] if choice.index.0 == Some(0) || choice.index.0.is_none() => {
                Some(choice)
            }
            _ => return Err(Error::Malformed(Malformed::Chunk)),
        };
        if self.finished && choice.is_some() {
            return Err(Error::Malformed(Malformed::Chunk));
        }
        self.check_id(chunk.id.as_str())?;
        if let Some(usage) = &chunk.usage.0 {
            self.counters.merge(usage)?;
        }
        if let Some(choice) = choice {
            if let Some(delta) = &choice.delta.0 {
                self.text.push(delta.content.as_str())?;
            }
            self.choices = 1;
            choice
                .finish_reason
                .as_str()
                .clone_into(&mut self.finish_reason);
            self.finished = !self.finish_reason.is_empty();
        }
        Ok(())
    }

    fn check_id(&mut self, id: &str) -> Result<(), Error> {
        match &self.id {
            Some(canonical) if canonical != id => Err(Error::Malformed(Malformed::Chunk)),
            Some(_) => Ok(()),
            None => {
                if !id.is_empty() {
                    self.id = Some(id.to_owned());
                }
                Ok(())
            }
        }
    }

    fn capture(&mut self, chunk: &Chunk) {
        let model = chunk.model.as_str().trim();
        self.receipt.model = if model.is_empty() {
            self.requested_model.clone()
        } else {
            model.to_owned()
        };
        self.receipt.usage = self.counters.usage();
        self.receipt.usage_reported = self.counters.reported();
    }

    pub fn finish(self) -> Result<CompletionResult, Error> {
        let text = validated(self.text.as_str(), false)?;
        if self.choices != 1 || self.finish_reason != STOP {
            return Err(Error::StreamIncomplete);
        }
        let receipt = &*self.receipt;
        Ok(CompletionResult {
            text,
            usage: receipt.usage,
            usage_reported: receipt.usage_reported,
            model: receipt.model.clone(),
            ..CompletionResult::default()
        })
    }
}
