#[cfg(test)]
mod tests;

use base64ct::{Base64, Encoding as _};
use llm::openai::{request_body, text_format};
use serde_json::{Map, Value, json};

use super::error::Error;
use chatbot_provider::ai::llm::{InstructionProfile, adapt_instruction_messages};
use chatbot_provider::ai::{CompletionRequest, InputImage, Message, REASONING_EFFORT_LOWEST, Role};

#[derive(Debug)]
pub struct Preset {
    pub(super) model: String,
    pub(super) reasoning_effort: String,
}

impl Preset {
    pub(super) fn model<'a>(&'a self, request: &'a CompletionRequest) -> &'a str {
        request.model.as_deref().unwrap_or(&self.model)
    }

    fn reasoning_effort<'a>(&'a self, request: &'a CompletionRequest) -> Option<&'a str> {
        let effort = match request.reasoning_effort.as_deref() {
            Some(REASONING_EFFORT_LOWEST) if self.model(request) == "gpt-6.1-sol" => "low",
            Some(REASONING_EFFORT_LOWEST) => "none",
            None => &self.reasoning_effort,
            Some(requested) => requested,
        };
        (!effort.is_empty()).then_some(effort)
    }

    fn adapt(request: &CompletionRequest) -> Result<Vec<Message>, Error> {
        adapt_instruction_messages(&request.messages, InstructionProfile::OpenAi)
            .map_err(Error::Instructions)
    }
}
const INPUT_TEXT: &str = "input_text";
const EXPLICIT: &str = "explicit";
const WEB_SEARCH: &str = "web_search";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Stream,
    InputTokens,
}

pub fn responses_body(
    preset: &Preset,
    request: &CompletionRequest,
    mode: Mode,
) -> Result<Value, Error> {
    let model = preset.model(request);
    let cacheable = mode == Mode::Stream && supports_explicit_prompt_cache(model);
    let adapted = Preset::adapt(request)?;
    let input = responses_input(adapted, &request.input_images, mode, cacheable);
    let mut body = request_body(model, Value::Array(input));
    if mode == Mode::Stream {
        body.insert("temperature".into(), json!(1));
        body.insert("stream".into(), json!(true));
    }
    web_search_options(&mut body, request, mode);
    if let Some(format) = &request.response_format {
        body.insert(
            "text".into(),
            text_format(format.name.trim(), format.schema.clone(), format.strict),
        );
    }
    if let Some(effort) = preset.reasoning_effort(request) {
        body.insert("reasoning".into(), json!({ "effort": effort }));
    }
    if mode == Mode::Stream
        && let Some(cache_key) = request.cache_key.as_deref()
    {
        body.insert("prompt_cache_key".into(), json!(cache_key));
    }
    if cacheable {
        body.insert("prompt_cache_options".into(), json!({ "mode": EXPLICIT }));
    }
    Ok(Value::Object(body))
}

fn web_search_options(body: &mut Map<String, Value>, request: &CompletionRequest, mode: Mode) {
    if !request.web_search.allowed() {
        return;
    }
    let choice = if request.web_search.required() {
        "required"
    } else {
        "auto"
    };
    body.insert("tool_choice".into(), json!(choice));
    body.insert("tools".into(), json!([{ "type": WEB_SEARCH }]));
    body.insert("parallel_tool_calls".into(), json!(false));
    if let (Mode::Stream, Some(limit)) = (mode, request.max_tool_calls) {
        body.insert("max_tool_calls".into(), json!(limit.get()));
    }
}

fn responses_input(
    messages: Vec<Message>,
    images: &[InputImage],
    mode: Mode,
    cacheable: bool,
) -> Vec<Value> {
    let has_images = images.iter().any(|image| !image.data.is_empty());
    let last_user = if has_images {
        messages
            .iter()
            .rposition(|message| message.role == Role::User && !message.content.trim().is_empty())
    } else {
        None
    };
    let standalone = has_images && last_user.is_none();
    let mut input = Vec::with_capacity(messages.len() + usize::from(standalone));
    for (index, message) in messages.into_iter().enumerate() {
        let text = message.content.trim();
        if text.is_empty() {
            continue;
        }
        let text = if text.len() == message.content.len() {
            message.content
        } else {
            text.to_owned()
        };
        let attach = Some(index) == last_user;
        let breakpoint = cacheable && message.cache_breakpoint && message.role != Role::Assistant;
        let token_blocks = mode == Mode::InputTokens && message.role != Role::Assistant;
        let content = if attach || breakpoint || token_blocks {
            let mut block = Map::new();
            block.insert("type".into(), json!(INPUT_TEXT));
            block.insert("text".into(), Value::String(text));
            if breakpoint {
                block.insert(
                    "prompt_cache_breakpoint".into(),
                    json!({ "mode": EXPLICIT }),
                );
            }
            let mut items = Vec::with_capacity(if attach { 1 + images.len() } else { 1 });
            items.push(Value::Object(block));
            if attach {
                items.extend(images.iter().filter_map(input_image));
            }
            Value::Array(items)
        } else {
            Value::String(text)
        };
        input.push(input_message(mode, message.role.into_str(), content));
    }
    if standalone {
        let items: Vec<Value> = images.iter().filter_map(input_image).collect();
        input.push(input_message(
            mode,
            Role::User.into_str(),
            Value::Array(items),
        ));
    }
    input
}

pub fn input_message(mode: Mode, role: &str, content: Value) -> Value {
    let mut message = Map::new();
    if mode == Mode::InputTokens {
        message.insert("type".into(), json!("message"));
    }
    message.insert("role".into(), json!(role));
    message.insert("content".into(), content);
    Value::Object(message)
}

pub fn input_image(image: &InputImage) -> Option<Value> {
    let url = data_url(image)?;
    let mut item = Map::new();
    item.insert("type".into(), json!("input_image"));
    item.insert("detail".into(), json!("auto"));
    item.insert("image_url".into(), Value::String(url));
    Some(Value::Object(item))
}

pub fn data_url(image: &InputImage) -> Option<String> {
    if image.data.is_empty() {
        return None;
    }
    Some(format!(
        "data:{};base64,{}",
        image.mime_type.trim(),
        Base64::encode_string(&image.data)
    ))
}

pub fn supports_explicit_prompt_cache(model: &str) -> bool {
    let lowered = chatbot_platform::plaintext::lower(model.trim());
    let Some(rest) = lowered.strip_prefix("gpt-") else {
        return false;
    };
    let version = rest.split('-').next().unwrap_or_default();
    let (major, minor) = version.split_once('.').unwrap_or((version, ""));
    let minor = minor.split('.').next().unwrap_or_default();
    let Ok(major) = major.parse::<i64>() else {
        return false;
    };
    let minor = if minor.is_empty() {
        0
    } else {
        let Ok(minor) = minor.parse::<i64>() else {
            return false;
        };
        minor
    };
    major > 5 || (major == 5 && minor >= 6)
}
