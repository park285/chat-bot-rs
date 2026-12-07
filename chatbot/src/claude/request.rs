use std::fmt;

use serde_json::{Map, Value};

use super::schema::{self, SchemaError};
use crate::ai::{
    CompletionRequest, ConversationError, Failure, InlineImageError, Message,
    REASONING_EFFORT_LOWEST, Role, single_system_conversation,
};
use crate::platform::jsonwrite::{self, Object};
use crate::platform::plaintext;

const MAX_OUTPUT_TOKENS: u32 = 64_000;
const MAX_CACHE_BREAKPOINTS: usize = 4;
const WEB_SEARCH_TOOL_TYPE: &str = "web_search_20260209";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effort {
    #[default]
    Unset,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn parse(value: &str) -> Result<Self, EffortError> {
        match plaintext::lower(value.trim()).as_str() {
            "" => Ok(Self::Unset),
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            "xhigh" => Ok(Self::Xhigh),
            "max" => Ok(Self::Max),
            _ => Err(EffortError),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("claude effort must be low, medium, high, xhigh, or max")]
pub struct EffortError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    VideoInputUnsupported,
    Conversation(ConversationError),
    CacheBreakpoints(usize),
    Image {
        index: usize,
        source: InlineImageError,
    },
    Effort(EffortError),
    Schema(SchemaError),
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VideoInputUnsupported => formatter.write_str("build claude messages"),
            Self::Conversation(_) => {
                formatter.write_str("build claude messages: normalize conversation")
            }
            Self::CacheBreakpoints(count) => write!(
                formatter,
                "build claude messages: claude request has {count} cache breakpoints, limit is {MAX_CACHE_BREAKPOINTS}"
            ),
            Self::Image { index, .. } => write!(
                formatter,
                "build claude messages: append claude images: claude image input {index}"
            ),
            Self::Effort(_) => formatter.write_str("claude request effort"),
            Self::Schema(_) => formatter.write_str("build claude output schema"),
        }
    }
}

impl std::error::Error for BuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::VideoInputUnsupported => Some(&Failure::VideoInputUnsupported),
            Self::Conversation(source) => Some(source),
            Self::CacheBreakpoints(_) => None,
            Self::Image { source, .. } => Some(source),
            Self::Effort(source) => Some(source),
            Self::Schema(source) => Some(source),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Params {
    pub model: String,
    pub messages: Vec<String>,
    system: Option<String>,
    output_config: Option<String>,
    tools: Option<String>,
}

pub fn build(
    request: &CompletionRequest,
    model: &str,
    effort: Effort,
) -> Result<Params, BuildError> {
    if !request.videos.is_empty() {
        return Err(BuildError::VideoInputUnsupported);
    }
    let (system, messages) = messages(request)?;
    let model = request.model.as_deref().unwrap_or(model);
    let effort =
        request_effort(request.reasoning_effort.as_deref(), effort).map_err(BuildError::Effort)?;
    let schema = request
        .response_format
        .as_ref()
        .map(|format| schema::output_schema(&format.schema))
        .transpose()
        .map_err(BuildError::Schema)?;
    Ok(Params {
        model: model.to_owned(),
        messages,
        system,
        output_config: output_config(effort, schema.as_ref()),
        tools: tools(request),
    })
}

fn request_effort(requested: Option<&str>, configured: Effort) -> Result<Effort, EffortError> {
    match requested {
        None => Ok(configured),
        Some(REASONING_EFFORT_LOWEST) => Ok(Effort::Low),
        Some(other) => Effort::parse(other),
    }
}

type Rendered = (Option<String>, Vec<String>);

struct Turn {
    role: Role,
    blocks: Vec<String>,
}

fn messages(request: &CompletionRequest) -> Result<Rendered, BuildError> {
    let conversation =
        single_system_conversation(&request.messages).map_err(BuildError::Conversation)?;
    let system = conversation
        .system
        .as_ref()
        .filter(|message| !message.content.is_empty());
    let breakpoints = system
        .into_iter()
        .chain(&conversation.turns)
        .filter(|message| message.cache_breakpoint)
        .count();
    let mut turns: Vec<Turn> = conversation
        .turns
        .iter()
        .map(|turn| Turn {
            role: turn.role,
            blocks: vec![text_block(turn)],
        })
        .collect();
    if breakpoints > MAX_CACHE_BREAKPOINTS {
        return Err(BuildError::CacheBreakpoints(breakpoints));
    }
    if let Some(turn) = turns.last_mut() {
        append_images(&mut turn.blocks, request)?;
    }
    let rendered = turns
        .iter()
        .map(|turn| message(&turn.blocks, role_name(turn.role)))
        .collect();
    Ok((system.map(text_block), rendered))
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::System | Role::Developer | Role::Assistant => "assistant",
    }
}

fn text_block(message: &Message) -> String {
    let mut out = String::new();
    let mut block = Object::open(&mut out);
    block.string("text", &message.content);
    if message.cache_breakpoint {
        block.raw("cache_control", r#"{"type":"ephemeral"}"#);
    }
    block.string("type", "text");
    block.close();
    out
}

fn append_images(blocks: &mut Vec<String>, request: &CompletionRequest) -> Result<(), BuildError> {
    for (index, image) in request.input_images.iter().enumerate() {
        let mime_type = image
            .inline_mime_type()
            .map_err(|source| BuildError::Image { index, source })?;
        let mut out = String::new();
        let mut block = Object::open(&mut out);
        let mut source = Object::open(block.key("source"));
        source.base64("data", &image.data);
        source.string("media_type", &plaintext::lower(mime_type));
        source.string("type", "base64");
        source.close();
        block.string("type", "image");
        block.close();
        blocks.push(out);
    }
    Ok(())
}

pub fn message(blocks: &[String], role: &str) -> String {
    let mut out = String::new();
    let mut message = Object::open(&mut out);
    jsonwrite::list(message.key("content"), blocks, |out, block| {
        out.push_str(block);
    });
    message.string("role", role);
    message.close();
    out
}

fn output_config(effort: Effort, schema: Option<&Map<String, Value>>) -> Option<String> {
    if effort == Effort::Unset && schema.is_none() {
        return None;
    }
    let mut out = String::new();
    let mut config = Object::open(&mut out);
    if effort != Effort::Unset {
        config.string("effort", effort.as_str());
    }
    if let Some(schema) = schema {
        let mut format = Object::open(config.key("format"));
        jsonwrite::write_object(format.key("schema"), schema);
        format.string("type", "json_schema");
        format.close();
    }
    config.close();
    Some(out)
}

fn tools(request: &CompletionRequest) -> Option<String> {
    if !request.web_search.allowed() {
        return None;
    }
    let mut out = String::from("[");
    let mut tool = Object::open(&mut out);
    if let Some(max_uses) = request.max_tool_calls {
        tool.raw("max_uses", &max_uses.to_string());
    }
    tool.string("name", "web_search");
    tool.string("type", WEB_SEARCH_TOOL_TYPE);
    tool.close();
    out.push(']');
    Some(out)
}

pub fn generation_body(params: &Params) -> String {
    let mut out = String::new();
    let mut body = Object::open(&mut out);
    body.raw("max_tokens", &MAX_OUTPUT_TOKENS.to_string());
    shared_fields(&mut body, params);
    body.raw("stream", "true");
    body.close();
    out
}

pub fn count_body(params: &Params) -> String {
    let mut out = String::new();
    let mut body = Object::open(&mut out);
    shared_fields(&mut body, params);
    body.close();
    out
}

fn shared_fields(body: &mut Object<'_>, params: &Params) {
    jsonwrite::list(body.key("messages"), &params.messages, |out, message| {
        out.push_str(message);
    });
    body.string("model", &params.model);
    if let Some(config) = &params.output_config {
        body.raw("output_config", config);
    }
    if let Some(system) = &params.system {
        jsonwrite::list(body.key("system"), [system], |out, block| {
            out.push_str(block);
        });
    }
    if let Some(tools) = &params.tools {
        body.raw("tools", tools);
    }
}
