use chatbot_platform::errorchain::Chain;
use serde_json::json;
use std::assert_matches;

use super::{ask, client, message_sse, recorded};
use crate::{AccumulateError, CompleteFailure, Invalid, ProviderError};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline};
use chatbot_provider::ai::{CompletionRequest, WebSearch, provider_status};

const START: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"content\":[],\"usage\":{\"input_tokens\":4}}}\n\n";
const TEXT: &str = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hi\"}}\n\n";
const DONE: &str = "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n";

async fn failed(body: String) -> (String, CompleteFailure) {
    let stub = Stub::start(vec![Reply::events(body).header("request-id", "req_9")]).await;
    let error = client(&stub.url)
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("failure");
    (Chain(&error).to_string(), error.failure)
}

#[tokio::test]
async fn error_events_become_status_errors_that_are_not_retried() {
    let body = format!(
        "{START}event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"overloaded_error\",\"message\":\"busy\"}}}}\n\n"
    );
    let stub = Stub::start(vec![Reply::events(body).header("request-id", "req_9")]).await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("error event");
    assert_eq!(
        Chain(&error).to_string(),
        "stream claude message: claude provider request failed: claude status 200 type=overloaded_error request_id=req_9"
    );
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(200)
    );
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.observations()[0].usage.input, 4);
}

#[tokio::test]
async fn an_unterminated_final_event_is_dropped() {
    let body = format!("{START}{TEXT}{}", DONE.trim_end());
    let (text, failure) = failed(body).await;
    assert_matches!(
        &failure,
        CompleteFailure::Validate(Invalid::StopReason(reason)) if reason.is_empty(),
        "{failure:?}",
    );
    assert_eq!(
        text,
        "validate claude response: terminal stop reason \"\": claude response is invalid"
    );
}

#[tokio::test]
async fn events_without_a_name_or_data_are_ignored() {
    let unnamed = "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"}}\n\n";
    let body = format!(
        "{START}{unnamed}event: ping\ndata: {{}}\n\nevent: message_delta\ndata:\n\n{TEXT}event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n{DONE}"
    );
    let stub = Stub::start(vec![Reply::events(body)]).await;
    let result = client(&stub.url)
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, "hi");
    assert!(result.usage_reported);
}

#[tokio::test]
async fn malformed_events_fail_without_provider_detail() {
    let (text, failure) = failed(format!("{START}event: message_delta\ndata: {{nope\n\n")).await;
    assert_matches!(failure, CompleteFailure::Stream(ProviderError::Request(_)));
    assert_eq!(
        text,
        "stream claude message: claude provider request failed: decode claude stream event"
    );
    let out_of_order = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\"}}\n\n";
    let (text, failure) = failed(format!("{START}{out_of_order}")).await;
    assert_matches!(
        failure,
        CompleteFailure::Accumulate(AccumulateError::BlockOrder)
    );
    assert_eq!(
        text,
        "accumulate claude stream: claude response is invalid: content block started out of order"
    );
}

fn accumulate(message: &mut crate::stream::Message, event: &serde_json::Value) {
    message
        .accumulate(event.as_object().expect("object"))
        .expect("valid event");
}

#[test]
fn either_stop_flushes_pending_deltas_and_a_late_delta_is_not_lost() {
    for stop in ["content_block_stop", "message_stop"] {
        let mut message = crate::stream::Message::default();
        accumulate(
            &mut message,
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"a"}}),
        );
        let delta = |text: &str| json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}});
        accumulate(&mut message, &delta("b"));
        accumulate(&mut message, &json!({"type":stop,"index":0}));
        assert_eq!(message.content[0].raw["text"], "ab");
        accumulate(&mut message, &json!({"type":"message_stop"}));
        assert_eq!(message.content[0].raw["text"], "ab");
        accumulate(&mut message, &delta("c"));
        accumulate(&mut message, &json!({"type":"message_stop"}));
        assert_eq!(message.content[0].raw["text"], "abc");
    }
}

#[test]
fn malformed_tool_delta_keeps_the_original_then_resets_on_the_next_stop() {
    let mut message = crate::stream::Message::default();
    accumulate(
        &mut message,
        &json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","input":{"previous":1}}}),
    );
    accumulate(
        &mut message,
        &json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}),
    );
    accumulate(
        &mut message,
        &json!({"type":"content_block_stop","index":0}),
    );
    assert_eq!(message.content[0].raw["input"], json!({"previous":1}));
    accumulate(&mut message, &json!({"type":"message_stop"}));
    assert_eq!(message.content[0].raw["input"], json!({}));
}

#[tokio::test]
async fn streamed_tool_input_is_echoed_on_continuation() {
    let paused = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"content\":[]}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srv\",\"name\":\"web_search\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"<b>\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"pause_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
    );
    let done = message_sse(
        r#"{"model":"m","content":[{"type":"text","text":"끝"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
    );
    let stub = Stub::start(vec![Reply::events(paused), Reply::events(done)]).await;
    let request = CompletionRequest {
        web_search: WebSearch::Allowed,
        ..ask("q")
    };
    client(&stub.url)
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    let second = String::from_utf8(stub.captured()[1].body.clone()).expect("utf8");
    assert!(
        second.contains(r#"{"content":[{"id":"srv","input":{"query":"<b>"},"name":"web_search","type":"server_tool_use"}],"role":"assistant"}"#),
        "{second}"
    );
    assert_eq!(
        stub.captured()[1].json()["messages"][1]["content"][0]["input"],
        json!({"query": "<b>"})
    );
}

#[tokio::test]
async fn partial_usage_uses_the_input_estimate_only_for_the_local_total() {
    for (fields, expected) in [
        (json!({"output_tokens":7}), 127),
        (json!({"cache_read_input_tokens":5,"output_tokens":7}), 127),
        (json!({"input_tokens":0,"output_tokens":7}), 7),
        (json!({"input_tokens":9}), 9),
    ] {
        let body = json!({"model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":fields});
        let stub = Stub::start(vec![Reply::events(message_sse(&body.to_string()))]).await;
        let (client, recorded) = recorded(&stub.url, 1, None);
        let mut result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("answer");
        let complete =
            fields.get("input_tokens").is_some() && fields.get("output_tokens").is_some();
        assert_eq!(recorded.observations()[0].usage.reported, complete);
        assert_eq!(result.usage_reported, complete);
        if result.needs_input_count() {
            result.apply_input_count(120);
        }
        assert_eq!(result.usage.total, expected);
        assert_eq!(result.usage_reported, complete);
    }
}
