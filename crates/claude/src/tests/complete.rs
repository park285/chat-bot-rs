use std::assert_matches;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use serde_json::{Value, json};

use super::super::{CompleteFailure, Invalid, ProviderError};
use super::{API_KEY, SEARCHED, WORKSPACE, ask, client, message_sse, recorded, structured_request};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline};
use chatbot_provider::ai::{
    Citation, CompletionRequest, Failure, Message, Role, TokenUsage, Video, WebSearch,
    provider_status, provider_transport,
};

const STREAM_BODY: &str = concat!(
    "event: message_start\n",
    r#"data: {"type":"message_start","message":{"id":"m","type":"message","role":"assistant","model":"claude-test-model","content":[],"stop_reason":null,"usage":{"input_tokens":10,"output_tokens":1}}}"#,
    "\n\nevent: content_block_start\n",
    r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
    "\n\nevent: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hel"}}"#,
    "\n\nevent: content_block_delta\n",
    r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}"#,
    "\n\nevent: content_block_stop\n",
    r#"data: {"type":"content_block_stop","index":0}"#,
    "\n\nevent: message_delta\n",
    r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":5}}"#,
    "\n\nevent: message_stop\n",
    r#"data: {"type":"message_stop"}"#,
    "\n\n",
);

#[tokio::test]
async fn sends_structured_claude_request() {
    let stub = Stub::start(vec![Reply::events(message_sse(SEARCHED))]).await;
    client(&stub.url)
        .complete(&structured_request(), deadline(), None)
        .await
        .expect("complete");
    let captured = stub.captured().remove(0);
    assert_eq!(captured.target, "/v1/messages");
    assert_eq!(
        captured.header("authorization"),
        Some(format!("Bearer {API_KEY}").as_str())
    );
    assert_eq!(captured.header("anthropic-workspace-id"), Some(WORKSPACE));
    let body = captured.json();
    for field in ["temperature", "thinking", "tool_choice"] {
        assert!(body.get(field).is_none(), "{field}");
    }
    assert_eq!(body["model"], "claude-test-model");
    assert_eq!(body["max_tokens"], 64000);
    assert_eq!(body["stream"], true);
    assert_eq!(
        body["tools"],
        json!([{"max_uses": 2, "name": "web_search", "type": "web_search_20260209"}])
    );
    assert_eq!(
        body["system"],
        json!([
            {"text": "[APPLICATION INVARIANTS]\nsystem rules", "cache_control": {"type": "ephemeral"}, "type": "text"},
            {"text": "[DEVELOPER INSTRUCTIONS]\ndeveloper rules", "type": "text"}
        ])
    );
    let messages = body["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(
        messages[0]["content"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(
        messages[2]["content"][1]["source"]["media_type"],
        "image/png"
    );
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    let schema = &body["output_config"]["format"]["schema"];
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["properties"]["items"]["description"],
        "{maxItems: 4}"
    );
    assert!(schema["properties"]["items"].get("maxItems").is_none());
}

#[tokio::test]
async fn parses_search_usage_and_citations() {
    let stub = Stub::start(vec![Reply::events(message_sse(SEARCHED))]).await;
    let result = client(&stub.url)
        .complete(&structured_request(), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, r#"{"answer":"ok"}"#);
    assert_eq!(result.model, "claude-test-model-served");
    let usage = TokenUsage {
        input: 150,
        output: 40,
        total: 190,
        cached_input: 30,
        cache_write: 20,
        ..TokenUsage::default()
    };
    assert_eq!(result.usage, usage);
    assert!(result.usage_reported);
    assert_eq!(result.web_search_calls, 1);
    assert!(result.additional_cost_unknown);
    let source = Citation {
        title: "Source".to_owned(),
        url: "https://example.com/a".to_owned(),
    };
    assert_eq!(result.citations, [source]);
}

async fn rejected(body: &str, request: &CompletionRequest) -> CompleteFailure {
    let stub = Stub::start(vec![Reply::events(message_sse(body))]).await;
    client(&stub.url)
        .complete(request, deadline(), None)
        .await
        .expect_err("rejected")
        .failure
}

#[tokio::test]
async fn rejects_unsuccessful_terminal_states() {
    let refusal = r#"{"id":"m","type":"message","role":"assistant","model":"m","content":[],"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber","explanation":"x"},"usage":{"input_tokens":1,"output_tokens":0}}"#;
    let failure = rejected(refusal, &ask("q")).await;
    assert_matches!(
        &failure,
        CompleteFailure::Validate(Invalid::Refused(category)) if category == "cyber",
        "{failure:?}",
    );
    let cut = r#"{"id":"m","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"cut"}],"stop_reason":"max_tokens","usage":{"input_tokens":1,"output_tokens":1}}"#;
    let failure = rejected(cut, &ask("q")).await;
    assert_matches!(
        &failure,
        CompleteFailure::Validate(Invalid::StopReason(reason)) if reason == "max_tokens",
        "{failure:?}",
    );
    let plain = r#"{"id":"m","type":"message","role":"assistant","model":"m","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#;
    let required = CompletionRequest {
        web_search: WebSearch::Required,
        ..ask("q")
    };
    let failure = rejected(plain, &required).await;
    assert_matches!(
        failure,
        CompleteFailure::Validate(Invalid::SearchMissing),
        "{failure:?}"
    );
}

#[tokio::test]
async fn provider_error_body_is_not_exposed() {
    let stub = Stub::start(vec![Reply::json(
        429,
        r#"{"type":"error","error":{"type":"rate_limit_error","message":"echo user prompt secret"}}"#,
    )])
    .await;
    let error = client(&stub.url)
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("rate limited");
    assert_eq!(
        Chain(&error).to_string(),
        "stream claude message: claude provider request failed: claude status 429 type=rate_limit_error"
    );
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(429)
    );
    assert_eq!(stub.captured().len(), 1);
}

#[tokio::test]
async fn transport_error_hides_the_endpoint() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    drop(listener);
    let error = client(&url)
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("refused");
    assert!(provider_transport(&error).is_some(), "{error:?}");
    assert_eq!(
        Chain(&error).to_string(),
        "stream claude message: claude provider request failed: claude transport failed"
    );
}

#[tokio::test]
async fn accumulates_streamed_text() {
    let stub = Stub::start(vec![Reply::events(STREAM_BODY)]).await;
    let request = CompletionRequest {
        reasoning_effort: Some("LOW".to_owned()),
        ..ask("q")
    };
    let result = client(&stub.url)
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    let body = stub.captured().remove(0).json();
    assert_eq!(body["stream"], true);
    assert_eq!(body["output_config"], json!({"effort": "low"}));
    assert_eq!(result.text, "hello");
    assert_eq!((result.usage.input, result.usage.output), (10, 5));
}

#[tokio::test]
async fn count_input_tokens_uses_count_endpoint() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"input_tokens": 321}"#)]).await;
    let counted = client(&stub.url)
        .count_input_tokens(&structured_request(), deadline())
        .await
        .expect("count");
    assert_eq!(counted, 321);
    let captured = stub.captured().remove(0);
    assert_eq!(captured.target, "/v1/messages/count_tokens");
    let body = captured.json();
    assert!(body.get("max_tokens").is_none());
    assert!(body.get("stream").is_none());
    assert_eq!(
        body["tools"],
        json!([{"max_uses": 2, "name": "web_search", "type": "web_search_20260209"}])
    );
}

#[tokio::test]
async fn negative_token_counts_are_invalid() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"input_tokens": -1}"#)]).await;
    let error = client(&stub.url)
        .count_input_tokens(&ask("q"), deadline())
        .await
        .expect_err("negative");
    assert_eq!(
        error.to_string(),
        "count tokens: claude response is invalid"
    );
}

#[tokio::test]
async fn unsupported_inputs_are_rejected_before_any_request() {
    let stub = Stub::start(vec![Reply::events(message_sse(SEARCHED))]).await;
    let client = client(&stub.url);
    let video = CompletionRequest {
        videos: vec![Video::new("https://youtu.be/x")],
        ..ask("q")
    };
    let effort = CompletionRequest {
        reasoning_effort: Some("minimal".to_owned()),
        ..ask("q")
    };
    let assistant_last = CompletionRequest {
        messages: vec![
            Message::new(Role::User, "q"),
            Message::new(Role::Assistant, "a"),
        ],
        ..CompletionRequest::default()
    };
    let breakpoints = CompletionRequest {
        messages: ["s", "1", "2", "3", "4"]
            .iter()
            .zip([
                Role::System,
                Role::User,
                Role::Assistant,
                Role::User,
                Role::Assistant,
            ])
            .map(|(content, role)| Message::new(role, *content).cached())
            .chain([Message::new(Role::User, "5")])
            .collect(),
        ..CompletionRequest::default()
    };
    let cases = [
        (video, Failure::VideoInputUnsupported.to_string()),
        (effort, "claude effort must be".to_owned()),
        (assistant_last, "must end with a user message".to_owned()),
        (breakpoints, "5 cache breakpoints".to_owned()),
    ];
    for (request, want) in cases {
        let error = client
            .complete(&request, deadline(), None)
            .await
            .expect_err("rejected");
        assert!(
            Chain(&error).to_string().contains(&want),
            "{error} / {want}"
        );
        assert_matches!(error.failure, CompleteFailure::Build(_));
    }
    assert!(stub.captured().is_empty());
}

fn paused_turn() -> String {
    message_sse(concat!(
        r#"{"id":"m1","type":"message","role":"assistant","model":"m","content":["#,
        r#"{"type":"text","text":"검색 중 "},"#,
        r#"{"type":"server_tool_use","id":"srv_1","name":"web_search","input":{"query":"q"}}"#,
        r#"],"stop_reason":"pause_turn","usage":{"input_tokens":10,"output_tokens":2,"server_tool_use":{"web_search_requests":10,"web_fetch_requests":0}}}"#,
    ))
}

#[tokio::test]
async fn pause_turn_resumes_as_one_turn() {
    let resumed = message_sse(concat!(
        r#"{"id":"m2","type":"message","role":"assistant","model":"m","content":["#,
        r#"{"type":"web_search_tool_result","tool_use_id":"srv_1","content":[{"type":"web_search_result","title":"A","url":"https://example.com/a","encrypted_content":"x","page_age":""}]},"#,
        r#"{"type":"text","text":"완료"}"#,
        r#"],"stop_reason":"end_turn","usage":{"input_tokens":20,"output_tokens":3,"server_tool_use":{"web_search_requests":1,"web_fetch_requests":0}}}"#,
    ));
    let stub = Stub::start(vec![Reply::events(paused_turn()), Reply::events(resumed)]).await;
    let (client, recorded) = recorded(&stub.url, 1, None);
    let request = CompletionRequest {
        web_search: WebSearch::Allowed,
        ..ask("최신 소식")
    };
    let result = client
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    let captured = stub.captured();
    assert_eq!(captured.len(), 2);
    let second = captured[1].json();
    assert_eq!(
        second["messages"][1],
        json!({"content": [
            {"text": "검색 중 ", "type": "text"},
            {"id": "srv_1", "input": {"query": "q"}, "name": "web_search", "type": "server_tool_use"}
        ], "role": "assistant"})
    );
    assert_eq!(result.text, "검색 중 완료");
    assert_eq!(result.web_search_calls, 11);
    assert_eq!(result.citations.len(), 1);
    assert_eq!((result.usage.input, result.usage.output), (30, 5));
    let searches: Vec<i64> = recorded
        .observations()
        .iter()
        .map(|observation| observation.search_requests)
        .collect();
    assert_eq!(searches, [10, 1]);
}

#[tokio::test]
async fn pause_turn_beyond_the_continuation_limit_fails() {
    let stub = Stub::start(vec![Reply::events(paused_turn())]).await;
    let request = CompletionRequest {
        web_search: WebSearch::Allowed,
        ..ask("최신 소식")
    };
    let error = client(&stub.url)
        .complete(&request, deadline(), None)
        .await
        .expect_err("limit");
    assert_matches!(
        &error.failure,
        CompleteFailure::Validate(Invalid::StopReason(reason)) if reason == "pause_turn",
        "{error:?}",
    );
    assert_eq!(stub.captured().len(), 6);
    let last: Value = stub.captured()[5].json();
    assert_eq!(last["messages"].as_array().map(Vec::len), Some(6));
}

#[tokio::test]
async fn deadline_reports_context_deadline_exceeded() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let error = client(&stub.url)
        .complete(
            &ask("q"),
            tokio::time::Instant::now() + Duration::from_millis(200),
            None,
        )
        .await
        .expect_err("deadline");
    assert_matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Deadline(_))
    );
    assert_eq!(
        Chain(&error).to_string(),
        "stream claude message: claude provider request failed: deadline exceeded"
    );
    assert_eq!(error.result.model, "claude-test-model");
}

#[tokio::test]
async fn deadline_keeps_the_usage_streamed_before_it() {
    let started = concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{"id":"m2","type":"message","role":"assistant","model":"m","content":[],"stop_reason":null,"usage":{"input_tokens":20,"output_tokens":1,"server_tool_use":{"web_search_requests":1,"web_fetch_requests":0}}}}"#,
        "\n\n",
    );
    let stub = Stub::start(vec![
        Reply::events(paused_turn()),
        Reply::stall_after(started),
    ])
    .await;
    let error = client(&stub.url)
        .complete(
            &ask("q"),
            tokio::time::Instant::now() + Duration::from_secs(1),
            None,
        )
        .await
        .expect_err("deadline");
    assert_matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Deadline(_))
    );
    assert_eq!(
        (
            error.result.usage.input,
            error.result.usage.output,
            error.result.web_search_calls
        ),
        (30, 3, 11)
    );
}

fn partial_step(reason: &str, input: Option<i64>, output: i64, cached: i64) -> Reply {
    let mut usage = json!({"output_tokens":output,"cache_read_input_tokens":cached});
    if let Some(count) = input {
        usage["input_tokens"] = json!(count);
    }
    let message =
        json!({"content":[{"type":"text","text":"진행"}],"stop_reason":reason,"usage":usage});
    Reply::events(message_sse(&message.to_string()))
}

#[tokio::test]
async fn pause_usage_fills_only_the_matching_submission_and_preserves_explicit_zero() {
    for (first, next, expected) in [
        (None, Some(20), 145),
        (Some(0), None, 206),
        (None, None, 320),
        (Some(10), Some(0), 21),
    ] {
        let stub = Stub::start(vec![
            partial_step("pause_turn", first, 2, 6),
            partial_step("end_turn", next, 3, 5),
            Reply::json(200, r#"{"input_tokens":200}"#),
        ])
        .await;
        let (client, recorded) = recorded(&stub.url, 1, None);
        let mut result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("complete");
        assert_eq!(result.needs_input_count(), first.is_none());
        if result.needs_input_count() {
            result.apply_input_count(120);
        }
        assert_eq!(
            (result.usage.input, result.usage.output, result.usage.total),
            (expected, 5, expected + 5)
        );
        assert_eq!(result.usage.cached_input, 11);
        assert_eq!(result.usage_reported, first.is_some() && next.is_some());
        assert_eq!(recorded.observations().len(), 2);
        let captured = stub.captured();
        assert_eq!(captured.len(), 2 + usize::from(next.is_none()));
        if next.is_none() {
            assert_eq!(captured[2].target, "/v1/messages/count_tokens");
            assert_eq!(
                captured[2].json()["messages"],
                captured[1].json()["messages"]
            );
        }
    }
}

#[tokio::test]
async fn each_missing_continuation_input_is_counted_with_its_own_echoes() {
    let stub = Stub::start(vec![
        partial_step("pause_turn", Some(10), 2, 0),
        partial_step("pause_turn", None, 3, 0),
        Reply::json(200, r#"{"input_tokens":40}"#),
        partial_step("end_turn", None, 4, 0),
        Reply::json(200, r#"{"input_tokens":55}"#),
    ])
    .await;
    let result = client(&stub.url)
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    let calls = stub.captured();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[2].json()["messages"], calls[1].json()["messages"]);
    assert_eq!(calls[4].json()["messages"], calls[3].json()["messages"]);
    assert_ne!(calls[2].json()["messages"], calls[4].json()["messages"]);
    assert_eq!(result.usage.input, 105);
    assert_eq!(result.usage.total, 114);
    assert!(!result.needs_input_count());
    assert!(!result.usage_reported);
}
