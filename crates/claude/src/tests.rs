mod complete;
mod endpoint;
mod golden;
mod schema;
mod seam;
mod stream;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{Client, Settings};
use chatbot_provider::ai::attempt::Policy;
use chatbot_provider::ai::exchange::SharedRecorder;
use chatbot_provider::ai::exchange::fixture::{Recorded, http, policy};
use chatbot_provider::ai::{
    CompletionRequest, InputImage, Message, ResponseFormat, Role, WebSearch,
};

const API_KEY: &str = "test-key";
const WORKSPACE: &str = "wrkspc_test";
const MODEL: &str = "claude-test-model";

const SEARCHED: &str = r#"{
  "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-test-model-served",
  "content": [
    {"type": "thinking", "thinking": "", "signature": "sig"},
    {"type": "server_tool_use", "id": "srv_1", "name": "web_search", "input": {"query": "q"}},
    {"type": "web_search_tool_result", "tool_use_id": "srv_1", "content": [
      {"type": "web_search_result", "title": " Source ", "url": "https://example.com/a", "encrypted_content": "secret", "page_age": ""},
      {"type": "web_search_result", "title": "Plain", "url": "http://example.com/insecure", "encrypted_content": "secret", "page_age": ""}
    ]},
    {"type": "text", "text": "{\"answer\":"},
    {"type": "text", "text": "\"ok\"}"}
  ],
  "stop_reason": "end_turn", "stop_sequence": null,
  "usage": {"input_tokens": 100, "output_tokens": 40, "cache_read_input_tokens": 30, "cache_creation_input_tokens": 20,
    "server_tool_use": {"web_search_requests": 1, "web_fetch_requests": 0}}
}"#;

fn settings(base_url: &str) -> Settings<'_> {
    Settings {
        base_url,
        api_key: API_KEY,
        workspace_id: WORKSPACE,
        model: MODEL,
        effort: "medium",
    }
}

fn recorded(
    base_url: &str,
    attempts: u32,
    hedge_after: Option<Duration>,
) -> (Client, Arc<Recorded>) {
    with_policy(base_url, policy(attempts, hedge_after))
}

fn with_policy(base_url: &str, policy: Policy) -> (Client, Arc<Recorded>) {
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let client = Client::new(settings(base_url), http(), policy)
        .expect("client")
        .with_recorder(sink);
    (client, recorded)
}

fn client(base_url: &str) -> Client {
    recorded(base_url, 1, None).0
}

fn ask(content: &str) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, content)],
        ..CompletionRequest::default()
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(members) => members,
        other => panic!("not an object: {other}"),
    }
}

fn structured_request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![
            Message::new(Role::System, "system rules").cached(),
            Message::new(Role::Developer, "developer rules"),
            Message::new(Role::User, "earlier question").cached(),
            Message::new(Role::Assistant, "earlier answer"),
            Message::new(Role::User, "current question"),
        ],
        input_images: vec![InputImage {
            data: b"png-bytes".to_vec().into(),
            mime_type: "image/png".to_owned(),
            detail: String::new(),
        }],
        web_search: WebSearch::Allowed,
        max_tool_calls: NonZeroU32::new(2),
        response_format: Some(ResponseFormat {
            name: "answer".to_owned(),
            schema: object(json!({
                "type": "object", "required": ["items"],
                "properties": {"items": {"type": "array", "items": {"type": "string"}, "maxItems": 4}}
            })),
            strict: false,
        }),
        ..CompletionRequest::default()
    }
}

fn event(value: &Value) -> String {
    let kind = value["type"].as_str().unwrap_or_default();
    format!("event: {kind}\ndata: {value}\n\n")
}

fn block_events(index: usize, block: &Value) -> Vec<Value> {
    let start = |content: &Value| json!({"type": "content_block_start", "index": index, "content_block": content});
    let mut events = Vec::new();
    if block["type"] == "text" {
        events.push(start(&json!({"type": "text", "text": ""})));
        events.push(json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": block["text"]}}));
    } else {
        events.push(start(block));
    }
    events.push(json!({"type": "content_block_stop", "index": index}));
    events
}

fn message_sse(message: &str) -> String {
    let mut message: Value = serde_json::from_str(message).expect("fixture message");
    let delta = json!({
        "stop_reason": message["stop_reason"],
        "stop_sequence": null,
        "stop_details": message.get("stop_details").cloned().unwrap_or(Value::Null),
    });
    let usage = message["usage"].clone();
    message["stop_reason"] = Value::Null;
    let blocks = message["content"].take();
    message["content"] = json!([]);
    let mut events = vec![json!({"type": "message_start", "message": message})];
    for (index, block) in blocks.as_array().into_iter().flatten().enumerate() {
        events.extend(block_events(index, block));
    }
    events.push(json!({"type": "message_delta", "delta": delta, "usage": usage}));
    events.push(json!({"type": "message_stop"}));
    events.iter().map(event).collect()
}
