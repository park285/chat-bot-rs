mod endpoint;
mod golden;
mod ground;
mod seam;
mod stream;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Client, Settings};
use crate::ai::exchange::SharedRecorder;
use crate::ai::exchange::fixture::{Recorded, http, policy};

const API_KEY: &str = "probe-key-value";
const MODEL: &str = "claude-haiku-5-5";
const QUERY: &str = "오늘 서울 날씨";

fn settings(base_url: &str) -> Settings<'_> {
    Settings {
        base_url,
        api_key: API_KEY,
        model: MODEL,
        max_uses: 3,
        timeout: Duration::from_secs(30),
    }
}

fn client(base_url: &str) -> Client {
    Client::new(settings(base_url), http(), policy(1, None)).expect("client")
}

fn recorded(
    base_url: &str,
    attempts: u32,
    hedge_after: Option<Duration>,
) -> (Client, Arc<Recorded>) {
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let client = Client::new(settings(base_url), http(), policy(attempts, hedge_after))
        .expect("client")
        .with_recorder(sink);
    (client, recorded)
}

fn event(value: &Value) -> String {
    let kind = value["type"].as_str().unwrap_or_default();
    format!("event: {kind}\ndata: {value}\n\n")
}

fn block_events(index: usize, block: &Value) -> Vec<String> {
    let mut events = Vec::new();
    match (block["type"].as_str(), block["text"].as_str()) {
        (Some("text"), Some(text)) => {
            let mut start = block.clone();
            start["text"] = json!("");
            events.push(event(
                &json!({"type": "content_block_start", "index": index, "content_block": start}),
            ));
            let middle = text.chars().count() / 2;
            let head: String = text.chars().take(middle).collect();
            let tail: String = text.chars().skip(middle).collect();
            for part in [head, tail] {
                events.push(event(&json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": part}})));
            }
        }
        _ => events.push(event(
            &json!({"type": "content_block_start", "index": index, "content_block": block}),
        )),
    }
    events.push(event(
        &json!({"type": "content_block_stop", "index": index}),
    ));
    events.push(": keep-alive\n\n".to_owned());
    events.push(event(&json!({"type": "ping"})));
    events
}

fn stream_of(message: &str) -> String {
    let fixture: Value = serde_json::from_str(message).expect("fixture message");
    let start_usage = fixture["usage"]
        .get("input_tokens")
        .map_or_else(|| json!({}), |input| json!({"input_tokens": input}));
    let mut events = vec![event(&json!({
        "type": "message_start",
        "message": {"role": "assistant", "content": [], "usage": start_usage}
    }))];
    for (index, block) in fixture["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        events.extend(block_events(index, block));
    }
    let mut delta =
        json!({"type": "message_delta", "delta": {"stop_reason": fixture["stop_reason"]}});
    if let Some(usage) = fixture.get("usage") {
        delta["usage"] = usage.clone();
    }
    events.push(event(&delta));
    events.push(event(&json!({"type": "message_stop"})));
    events.concat()
}
