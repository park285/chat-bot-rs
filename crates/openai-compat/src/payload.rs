#[cfg(test)]
mod tests;

use base64ct::{Base64, Encoding as _};
use serde_json::{Map, Value, json};

use super::Preset;
use super::error::Error;
use chatbot_provider::ai::{CompletionRequest, InputImage, Message, Role};

const INPUT_TEXT: &str = "input_text";
const EXPLICIT: &str = "explicit";
const WEB_SEARCH: &str = "web_search";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Stream,
    InputTokens,
}

struct Entry<'a> {
    role: Role,
    content: &'a str,
    attach_images: bool,
    cache_breakpoint: bool,
}

fn entries(messages: &[Message], cacheable: bool, has_images: bool) -> Vec<Entry<'_>> {
    let last_user = messages
        .iter()
        .rposition(|message| message.role == Role::User && !message.content.trim().is_empty());
    messages
        .iter()
        .enumerate()
        .filter(|(_, message)| !message.content.trim().is_empty())
        .map(|(index, message)| Entry {
            role: message.role,
            content: message.content.trim(),
            attach_images: has_images && Some(index) == last_user,
            cache_breakpoint: cacheable
                && message.cache_breakpoint
                && message.role != Role::Assistant,
        })
        .collect()
}

pub fn responses_body(
    preset: &Preset,
    request: &CompletionRequest,
    mode: Mode,
) -> Result<Value, Error> {
    let model = preset.model(request);
    let cacheable = mode == Mode::Stream && supports_explicit_prompt_cache(model);
    let adapted = Preset::adapt(request)?;
    let entries = entries(&adapted, cacheable, !request.input_images.is_empty());
    let input = match mode {
        Mode::Stream => stream_input(&entries, &request.input_images),
        Mode::InputTokens => token_input(&entries, &request.input_images),
    };
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("input".into(), Value::Array(input));
    if mode == Mode::Stream {
        body.insert("temperature".into(), json!(1));
        body.insert("stream".into(), json!(true));
    }
    web_search_options(&mut body, request, mode);
    if let Some(format) = &request.response_format {
        let format = json!({"type": "json_schema", "name": format.name.trim(), "schema": format.schema, "strict": format.strict});
        body.insert("text".into(), json!({ "format": format }));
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

fn stream_input(entries: &[Entry<'_>], images: &[InputImage]) -> Vec<Value> {
    let mut input = Vec::with_capacity(entries.len() + 1);
    let mut attached = false;
    for entry in entries {
        let role = entry.role.as_str();
        if entry.attach_images
            && let Some(mut items) = text_with_images(entry.content, images)
        {
            if entry.cache_breakpoint {
                mark_breakpoint(&mut items);
            }
            input.push(json!({ "role": role, "content": items }));
            attached = true;
            continue;
        }
        if entry.cache_breakpoint {
            let block = json!({"type": INPUT_TEXT, "text": entry.content, "prompt_cache_breakpoint": { "mode": EXPLICIT }});
            input.push(json!({ "role": role, "content": [block] }));
            continue;
        }
        input.push(json!({ "role": role, "content": entry.content }));
    }
    if !attached && let Some(items) = image_items(images) {
        input.push(json!({ "role": Role::User.as_str(), "content": items }));
    }
    input
}

fn token_input(entries: &[Entry<'_>], images: &[InputImage]) -> Vec<Value> {
    let mut input = Vec::with_capacity(entries.len() + 1);
    let mut attached = false;
    for entry in entries {
        let role = entry.role.as_str();
        if entry.role == Role::Assistant {
            input.push(json!({ "type": "message", "role": role, "content": entry.content }));
            continue;
        }
        let mut content = vec![json!({ "type": INPUT_TEXT, "text": entry.content })];
        if entry.attach_images
            && let Some(items) = text_with_images(entry.content, images)
        {
            content = items;
            attached = true;
        }
        input.push(json!({ "type": "message", "role": role, "content": content }));
    }
    if !attached && let Some(items) = image_items(images) {
        input.push(json!({ "type": "message", "role": Role::User.as_str(), "content": items }));
    }
    input
}

fn text_with_images(content: &str, images: &[InputImage]) -> Option<Vec<Value>> {
    let images = image_items(images)?;
    let mut items = Vec::with_capacity(images.len() + 1);
    items.push(json!({ "type": INPUT_TEXT, "text": content }));
    items.extend(images);
    Some(items)
}

fn image_items(images: &[InputImage]) -> Option<Vec<Value>> {
    let items: Vec<Value> = images.iter().filter_map(input_image).collect();
    (!items.is_empty()).then_some(items)
}

pub fn input_image(image: &InputImage) -> Option<Value> {
    let url = data_url(image)?;
    let mut item = Map::new();
    item.insert("type".into(), json!("input_image"));
    let detail = image.detail.trim();
    if !detail.is_empty() {
        item.insert("detail".into(), json!(detail));
    }
    item.insert("image_url".into(), json!(url));
    Some(Value::Object(item))
}

pub fn data_url(image: &InputImage) -> Option<String> {
    if image.data.is_empty() {
        return None;
    }
    let declared = image.mime_type.trim();
    let mime_type = if declared.is_empty() {
        sniff_image(&image.data)
    } else {
        declared
    };
    Some(format!(
        "data:{mime_type};base64,{}",
        Base64::encode_string(&image.data)
    ))
}

pub fn sniff_image(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "image/gif"
    } else if data.len() >= 14 && data.starts_with(b"RIFF") && &data[8..14] == b"WEBPVP" {
        "image/webp"
    } else if data.starts_with(b"BM") {
        "image/bmp"
    } else {
        "application/octet-stream"
    }
}

fn mark_breakpoint(items: &mut [Value]) {
    if let Some(Value::Object(item)) = items
        .iter_mut()
        .find(|item| item.get("type").and_then(Value::as_str) == Some(INPUT_TEXT))
    {
        item.insert(
            "prompt_cache_breakpoint".into(),
            json!({ "mode": EXPLICIT }),
        );
    }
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
