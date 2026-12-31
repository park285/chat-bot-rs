use chatbot_platform::jsonwrite::{self, Object};
use serde_json::{Map, Value};

use super::request;
use llm::anthropic::{Block, Message, text_of};

pub fn message(message: &Message) -> String {
    let blocks: Vec<String> = message.content.iter().map(block).collect();
    request::message(&blocks, "assistant")
}

fn block(block: &Block) -> String {
    let mut out = String::new();
    let raw = &block.raw;
    match block.kind.as_str() {
        "text" => text(&mut out, raw),
        "thinking" => strings(&mut out, raw, &["signature", "thinking"], "thinking"),
        "redacted_thinking" => strings(&mut out, raw, &["data"], "redacted_thinking"),
        "server_tool_use" => server_tool_use(&mut out, raw),
        "web_search_tool_result" => search_result(&mut out, raw),
        "tool_use" => tool_use(&mut out, raw),
        _ => jsonwrite::write_object(&mut out, raw),
    }
    out
}

fn strings(out: &mut String, raw: &Map<String, Value>, names: &[&str], kind: &str) {
    let mut param = Object::open(out);
    for name in names {
        param.string(name, text_of(raw, name));
    }
    param.string("type", kind);
    param.close();
}

fn text(out: &mut String, raw: &Map<String, Value>) {
    let mut param = Object::open(out);
    param.string("text", text_of(raw, "text"));
    if let Some(Value::Array(citations)) = raw.get("citations") {
        jsonwrite::list(param.key("citations"), citations, citation);
    }
    param.string("type", "text");
    param.close();
}

fn citation(out: &mut String, value: &Value) {
    let Value::Object(raw) = value else {
        jsonwrite::write_value(out, value);
        return;
    };
    match text_of(raw, "type") {
        "web_search_result_location" => {
            let mut param = Object::open(out);
            optional(&mut param, raw, "title");
            for name in ["cited_text", "encrypted_index", "url"] {
                param.string(name, text_of(raw, name));
            }
            param.string("type", "web_search_result_location");
            param.close();
        }
        "char_location" => {
            let mut param = Object::open(out);
            optional(&mut param, raw, "document_title");
            param.string("cited_text", text_of(raw, "cited_text"));
            for name in ["document_index", "end_char_index", "start_char_index"] {
                let number = raw.get(name).and_then(Value::as_i64).unwrap_or_default();
                param.raw(name, &number.to_string());
            }
            param.string("type", "char_location");
            param.close();
        }
        _ => jsonwrite::write_object(out, raw),
    }
}

fn optional(param: &mut Object<'_>, raw: &Map<String, Value>, name: &str) {
    match raw.get(name) {
        Some(Value::String(text)) => param.string(name, text),
        Some(Value::Null) => param.raw(name, "null"),
        _ => {}
    }
}

fn present<'a>(raw: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    raw.get(name).filter(|value| !value.is_null())
}

fn caller(param: &mut Object<'_>, raw: &Map<String, Value>) {
    if let Some(value) = present(raw, "caller") {
        param.value("caller", value);
    }
}

fn server_tool_use(out: &mut String, raw: &Map<String, Value>) {
    let mut param = Object::open(out);
    param.string("id", text_of(raw, "id"));
    if let Some(input) = present(raw, "input") {
        param.value("input", input);
    }
    let name = text_of(raw, "name");
    if !name.is_empty() {
        param.string("name", name);
    }
    caller(&mut param, raw);
    param.string("type", "server_tool_use");
    param.close();
}

fn tool_use(out: &mut String, raw: &Map<String, Value>) {
    let mut param = Object::open(out);
    param.string("id", text_of(raw, "id"));
    if let Some(input) = present(raw, "input") {
        param.value("input", input);
    }
    param.string("name", text_of(raw, "name"));
    optional(&mut param, raw, "toolset_name");
    caller(&mut param, raw);
    param.string("type", "tool_use");
    param.close();
}

fn search_result(out: &mut String, raw: &Map<String, Value>) {
    let mut param = Object::open(out);
    match raw.get("content") {
        Some(Value::Array(items)) => jsonwrite::list(param.key("content"), items, search_item),
        content => {
            let code = content
                .and_then(Value::as_object)
                .map_or("", |content| text_of(content, "error_code"));
            let mut error = Object::open(param.key("content"));
            error.string("error_code", code);
            error.string("type", "web_search_tool_result_error");
            error.close();
        }
    }
    param.string("tool_use_id", text_of(raw, "tool_use_id"));
    caller(&mut param, raw);
    param.string("type", "web_search_tool_result");
    param.close();
}

fn search_item(out: &mut String, item: &Value) {
    let empty = Map::new();
    let raw = item.as_object().unwrap_or(&empty);
    let mut param = Object::open(out);
    for name in ["encrypted_content", "title", "url"] {
        param.string(name, text_of(raw, name));
    }
    optional(&mut param, raw, "page_age");
    param.string("type", "web_search_result");
    param.close();
}
