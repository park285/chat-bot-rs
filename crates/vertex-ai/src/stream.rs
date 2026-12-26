use std::borrow::Cow;

use chatbot_platform::jsonstrict::JsonObject;
use chatbot_platform::numeric::truncate_i64;
use reqwest::Response;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::error::Category;
use serde_json::{Map, Number, Value};

use chatbot_provider::ai::exchange::nullable;

const EVENT_BYTES: usize = 8 << 20;
const TOTAL_BYTES: usize = 64 << 20;
type Details = Vec<Option<Map<String, Value>>>;

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Chunk {
    #[serde(deserialize_with = "nullable")]
    pub candidates: Vec<Option<Candidate>>,
    #[serde(deserialize_with = "nullable")]
    pub model_version: String,
    pub prompt_feedback: Option<PromptFeedback>,
    pub usage_metadata: Option<UsageMetadata>,
    #[serde(deserialize_with = "reported_error")]
    error: Option<ApiError>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Candidate {
    pub content: Option<Content>,
    #[serde(deserialize_with = "nullable")]
    pub finish_reason: String,
    pub grounding_metadata: Option<GroundingMetadata>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Content {
    #[serde(deserialize_with = "nullable")]
    pub parts: Vec<Option<Part>>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Part {
    #[serde(deserialize_with = "nullable")]
    pub text: String,
    #[serde(deserialize_with = "nullable")]
    pub thought: bool,
    pub inline_data: Option<InlineData>,
    pub tool_call: Option<ToolCall>,
    pub tool_response: Option<ToolResponse>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct InlineData {
    #[serde(deserialize_with = "nullable")]
    pub mime_type: String,
    #[serde(deserialize_with = "nullable")]
    pub data: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolCall {
    #[serde(deserialize_with = "nullable")]
    pub tool_type: String,
    #[serde(deserialize_with = "nullable")]
    pub args: Map<String, Value>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolResponse {
    #[serde(deserialize_with = "nullable")]
    pub tool_type: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct GroundingMetadata {
    #[serde(deserialize_with = "nullable")]
    pub web_search_queries: Vec<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub image_search_queries: Vec<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub grounding_chunks: Vec<Option<GroundingChunk>>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct GroundingChunk {
    pub web: Option<Web>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Web {
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    #[serde(deserialize_with = "nullable")]
    pub uri: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptFeedback {
    #[serde(deserialize_with = "nullable")]
    pub block_reason: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageMetadata {
    #[serde(deserialize_with = "optional_int32")]
    pub prompt_token_count: Option<i32>,
    #[serde(deserialize_with = "optional_int32")]
    pub candidates_token_count: Option<i32>,
    #[serde(deserialize_with = "optional_int32")]
    pub total_token_count: Option<i32>,
    #[serde(deserialize_with = "optional_int32")]
    pub cached_content_token_count: Option<i32>,
    #[serde(deserialize_with = "optional_int32")]
    pub thoughts_token_count: Option<i32>,
    #[serde(deserialize_with = "optional_int32")]
    pub tool_use_prompt_token_count: Option<i32>,
    #[serde(deserialize_with = "nullable")]
    pub prompt_tokens_details: Vec<Option<ModalityCount>>,
    #[serde(deserialize_with = "nullable")]
    pub candidates_tokens_details: Vec<Option<ModalityCount>>,
    #[serde(deserialize_with = "nullable")]
    pub tool_use_prompt_tokens_details: Vec<Option<ModalityCount>>,
    #[serde(deserialize_with = "nullable")]
    pub traffic_type: String,
}

impl Chunk {
    pub const fn take_error(&mut self) -> Option<ApiError> {
        self.error.take()
    }
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct ModalityCount {
    #[serde(deserialize_with = "nullable")]
    pub modality: String,
    #[serde(deserialize_with = "int32")]
    pub token_count: i32,
}

#[derive(Deserialize, Default, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct ApiError {
    #[serde(deserialize_with = "nullable")]
    pub code: i64,
    #[serde(deserialize_with = "nullable")]
    pub message: String,
    #[serde(deserialize_with = "nullable")]
    pub status: String,
    #[serde(deserialize_with = "nullable")]
    details: Details,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ErrorEnvelope {
    error: Option<ApiError>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct CountBody {
    #[serde(deserialize_with = "int32")]
    pub total_tokens: i32,
}

impl UsageMetadata {
    pub fn merge_counts(&mut self, next: &Self) {
        for (current, reported) in [
            (&mut self.prompt_token_count, next.prompt_token_count),
            (
                &mut self.candidates_token_count,
                next.candidates_token_count,
            ),
            (&mut self.total_token_count, next.total_token_count),
            (
                &mut self.cached_content_token_count,
                next.cached_content_token_count,
            ),
            (&mut self.thoughts_token_count, next.thoughts_token_count),
            (
                &mut self.tool_use_prompt_token_count,
                next.tool_use_prompt_token_count,
            ),
        ] {
            if let Some(count) = reported {
                *current = Some(count);
            }
        }
        if next.total_token_count.is_none()
            && self
                .total_token_count
                .is_some_and(|total| i64::from(total) < self.component_total())
        {
            self.total_token_count = None;
        }
    }

    pub(super) fn component_total(&self) -> i64 {
        [
            self.prompt_token_count,
            self.candidates_token_count,
            self.thoughts_token_count,
            self.tool_use_prompt_token_count,
        ]
        .into_iter()
        .flatten()
        .map(i64::from)
        .sum()
    }

    pub const fn reported(&self) -> bool {
        matches!(self.prompt_token_count, Some(0..))
            && matches!(self.candidates_token_count, Some(0..))
    }
}

fn int32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    optional_int32(deserializer).map(Option::unwrap_or_default)
}

fn optional_int32<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i32>, D::Error> {
    let Some(number) = Option::<Number>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let whole = match number.as_i64() {
        Some(integer) => i32::try_from(integer).ok(),
        None => number
            .as_f64()
            .filter(|float| float.fract() == 0.0)
            .and_then(truncate_i64)
            .and_then(|integer| i32::try_from(integer).ok()),
    };
    whole
        .map(Some)
        .ok_or_else(|| D::Error::custom(format_args!("{number} is not an int32 token count")))
}

fn reported_error<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ApiError>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<ApiError>(value)
        .map(Some)
        .map_err(D::Error::custom)
}

pub fn api_error(raw: &[u8]) -> Option<ApiError> {
    serde_json::from_slice::<ErrorEnvelope>(raw).ok()?.error
}

#[derive(Debug, thiserror::Error)]
pub enum ChunkFailure {
    #[error("decode vertex ai stream chunk")]
    Json,
    #[error("vertex ai stream chunk has an unexpected shape")]
    Shape,
    #[error("invalid vertex ai stream chunk")]
    Line,
    #[error("vertex ai stream reported an error")]
    Api(ApiError),
}

impl ChunkFailure {
    fn decoding(error: &serde_json::Error) -> Self {
        if error.classify() == Category::Data {
            Self::Shape
        } else {
            Self::Json
        }
    }
}

fn extract_sse_data(token: &[u8]) -> Result<Option<Cow<'_, [u8]>>, ChunkFailure> {
    let mut single: Option<&[u8]> = None;
    let mut joined: Option<Vec<u8>> = None;
    for raw_line in token.split(|&byte| byte == b'\n') {
        let line = drop_cr(raw_line);
        if line.is_empty() || line.starts_with(b":") {
            continue;
        }
        let (field, rest) = line.split_once(|&byte| byte == b':').unwrap_or((line, &[]));
        match field {
            b"data" => {
                let value = rest.trim_prefix(b" ");
                if let Some(buffer) = &mut joined {
                    buffer.push(b'\n');
                    buffer.extend_from_slice(value);
                } else if let Some(first) = single.take() {
                    let mut buffer = Vec::with_capacity(first.len() + 1 + value.len());
                    buffer.extend_from_slice(first);
                    buffer.push(b'\n');
                    buffer.extend_from_slice(value);
                    joined = Some(buffer);
                } else {
                    single = Some(value);
                }
            }
            b"event" | b"id" | b"retry" => {}
            _ => {
                return Err(api_error(token).map_or(ChunkFailure::Line, ChunkFailure::Api));
            }
        }
    }
    Ok(joined.map(Cow::Owned).or_else(|| single.map(Cow::Borrowed)))
}

pub fn decode(token: &[u8]) -> Result<Option<Chunk>, ChunkFailure> {
    if token.is_empty() {
        return Ok(None);
    }
    let Some(data) = extract_sse_data(token)? else {
        return Ok(None);
    };
    let chunk: Option<JsonObject<Chunk>> =
        serde_json::from_slice(&data).map_err(|error| ChunkFailure::decoding(&error))?;
    let Some(JsonObject(mut chunk)) = chunk else {
        return Ok(Some(Chunk::default()));
    };
    if let Some(error) = chunk.error.take() {
        return Err(ChunkFailure::Api(error));
    }
    Ok(Some(chunk))
}

#[derive(Debug)]
pub enum ScanError {
    Transport(reqwest::Error),
    TooLarge,
}

pub struct Scanner {
    response: Response,
    buffer: Vec<u8>,
    start: usize,
    scan_from: usize,
    total: usize,
    done: bool,
}

impl Scanner {
    pub const fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            start: 0,
            scan_from: 0,
            total: 0,
            done: false,
        }
    }

    pub async fn next(&mut self) -> Result<Option<&[u8]>, ScanError> {
        loop {
            if let Some((end, next_start)) = self.separator() {
                return self.consume(end, next_start).map(Some);
            }
            if self.buffer.len() - self.start > EVENT_BYTES {
                return Err(ScanError::TooLarge);
            }
            if self.done {
                let end = self.buffer.len();
                return (self.start != end)
                    .then(|| self.consume(end, end))
                    .transpose();
            }
            self.fill().await?;
        }
    }

    async fn fill(&mut self) -> Result<(), ScanError> {
        match self.response.chunk().await.map_err(ScanError::Transport)? {
            Some(chunk) => {
                self.total += chunk.len();
                if self.total > TOTAL_BYTES {
                    return Err(ScanError::TooLarge);
                }
                self.compact();
                self.buffer.extend_from_slice(&chunk);
            }
            None => self.done = true,
        }
        Ok(())
    }

    fn compact(&mut self) {
        self.buffer.drain(..self.start);
        self.scan_from = self.scan_from.saturating_sub(self.start);
        self.start = 0;
    }

    fn separator(&mut self) -> Option<(usize, usize)> {
        let len = self.buffer.len();
        let mut cursor = self.scan_from.max(self.start);
        while let Some(offset) = self.buffer[cursor..].iter().position(|&byte| byte == b'\n') {
            let nl = cursor + offset;
            let event_end = if nl > self.start && self.buffer[nl - 1] == b'\r' {
                nl - 1
            } else {
                nl
            };
            if nl + 1 >= len {
                self.scan_from = nl;
                return None;
            }
            if self.buffer[nl + 1] == b'\n' {
                return Some((event_end, nl + 2));
            }
            if self.buffer[nl + 1] == b'\r' {
                if nl + 2 >= len {
                    self.scan_from = nl;
                    return None;
                }
                if self.buffer[nl + 2] == b'\n' {
                    return Some((event_end, nl + 3));
                }
            }
            cursor = nl + 1;
        }
        self.scan_from = len;
        None
    }

    fn consume(&mut self, end: usize, next_start: usize) -> Result<&[u8], ScanError> {
        let start = self.start;
        if end - start > EVENT_BYTES {
            return Err(ScanError::TooLarge);
        }
        self.start = next_start;
        self.scan_from = self.scan_from.max(self.start);
        Ok(drop_cr(&self.buffer[start..end]))
    }
}

fn drop_cr(token: &[u8]) -> &[u8] {
    token.trim_suffix(b"\r")
}
