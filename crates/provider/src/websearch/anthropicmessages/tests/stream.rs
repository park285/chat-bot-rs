use chatbot_observability::analytics::{Outcome, Provider, Usage};
use chatbot_platform::errorchain::Chain;

use super::super::{Error, StreamError};
use super::{QUERY, client, recorded};
use crate::ai::Failure;
use crate::ai::exchange::fixture::{Reply, Stub, deadline};

const START: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"content\":[],\"usage\":{\"input_tokens\":10}}}\n\n";
const TEXT_START: &str = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n";
const DELTA: &str = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"a\"}}\n\n";
const STOP: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

fn data(json: &str) -> String {
    format!("data: {json}\n\n")
}

#[tokio::test]
async fn usage_comes_from_the_final_message_delta() {
    let stream = [
        data(r#"{"type":"message_start","message":{"content":[],"usage":{"input_tokens":10,"output_tokens":1}}}"#),
        TEXT_START.to_owned(),
        data(r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"근거"}}"#),
        data(r#"{"type":"content_block_delta","index":0,"delta":{"type":"citations_delta","citation":{}}}"#),
        data(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":30,"output_tokens":7,"cache_read_input_tokens":4,"server_tool_use":{"web_search_requests":1}}}"#),
        STOP.to_owned(),
    ]
    .concat();
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    let (client, recorded) = recorded(&stub.url, 1, None);
    let grounding = client
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    assert_eq!(
        (grounding.brief.as_str(), grounding.search_requests),
        ("근거", 1)
    );
    let [observation] = recorded.observations().try_into().expect("one observation");
    assert_eq!(observation.outcome, Some(Outcome::Succeeded));
    assert_eq!(observation.provider, Provider::AnthropicCompatible);
    assert_eq!(
        (
            observation.model.as_str(),
            observation.region.as_str(),
            observation.operation.as_str()
        ),
        ("claude-haiku-5-5", "", "grounding")
    );
    assert_eq!(
        observation.usage,
        Usage {
            reported: true,
            input: 34,
            output: 7,
            cached_input: 4,
            cache_write: 0,
            reasoning_output: 0
        }
    );
    assert_eq!(observation.search_requests, 1);
    assert!(observation.additional_cost_unknown);
}

#[tokio::test]
async fn framing_past_the_event_limit_is_accepted_until_the_stream_limit() {
    let within = (1 << 20) * 3 / 2 / DELTA.len() + 1;
    let stream = [START, TEXT_START, &DELTA.repeat(within), STOP].concat();
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    let grounding = client(&stub.url)
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    assert_eq!(grounding.brief.len(), within);
    let oversized = (2 << 20) / DELTA.len() + 1;
    let stream = [START, TEXT_START, &DELTA.repeat(oversized), STOP].concat();
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    let error = client(&stub.url)
        .ground_until(QUERY, deadline())
        .await
        .expect_err("too large");
    assert!(
        matches!(error, Error::Stream(StreamError::TooLarge)),
        "{error:?}"
    );
    assert_eq!(
        Chain(&error).to_string(),
        "read anthropic messages stream: anthropic messages response body exceeds limit"
    );
}

#[tokio::test]
async fn broken_streams_fail_without_provider_text() {
    let partial = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"partial\"}}\n\n";
    for (stream, want, failure) in [
        ([START, partial].concat(), StreamError::Incomplete, Failure::StreamIncomplete),
        ([START, "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"leaked\"}}\n\n"].concat(), StreamError::Failed("overloaded_error".to_owned()), Failure::StreamFailed),
        (data(r#"{"error":{"message":"leaked"}}"#), StreamError::Failed(String::new()), Failure::StreamFailed),
        ([START, DELTA].concat(), StreamError::DeltaWithoutBlock, Failure::MalformedProviderEnvelope),
        ([START, "data: {not json\n\n"].concat(), StreamError::Decode, Failure::MalformedProviderEnvelope),
        ([START, &data(r#"{"type":"content_block_start","index":1,"content_block":{"type":"text"}}"#)].concat(), StreamError::BlockOutOfOrder, Failure::MalformedProviderEnvelope),
        (data(r#"{"type":"message_start"}"#), StreamError::MessageWithoutBody, Failure::MalformedProviderEnvelope),
        (data(r#"{"type":"message_start","type":"message_start","message":{}}"#), StreamError::Decode, Failure::MalformedProviderEnvelope),
    ] {
        let stub = Stub::start(vec![Reply::events(stream)]).await;
        let error = client(&stub.url).ground_until(QUERY, deadline()).await.expect_err("broken");
        let Error::Stream(found) = &error else {
            panic!("unexpected {error:?}");
        };
        assert_eq!(found, &want);
        assert_eq!(std::error::Error::source(found).and_then(|source| source.downcast_ref::<Failure>()), Some(&failure));
        let message = error.to_string();
        assert!(!message.contains("leaked") && !message.contains("partial"), "{message}");
    }
}

#[tokio::test]
async fn null_and_unknown_events_are_ignored() {
    let stream = [
        START,
        &data("null"),
        &data(r#"{"type":"ping"}"#),
        TEXT_START,
        DELTA,
        STOP,
    ]
    .concat();
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    let grounding = client(&stub.url)
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    assert_eq!(grounding.brief, "a");
}

#[tokio::test]
async fn usage_is_reported_only_after_message_delta() {
    let start = data(
        r#"{"type":"message_start","message":{"content":[],"usage":{"input_tokens":25,"output_tokens":1}}}"#,
    );
    let delta = data(
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":25,"output_tokens":40}}"#,
    );
    let failure = data(r#"{"type":"error","error":{"type":"overloaded_error"}}"#);
    for (stream, want) in [
        ([start.as_str(), &failure].concat(), Usage::default()),
        (
            [start.as_str(), &delta].concat(),
            Usage {
                reported: true,
                input: 25,
                output: 40,
                cached_input: 0,
                cache_write: 0,
                reasoning_output: 0,
            },
        ),
    ] {
        let stub = Stub::start(vec![Reply::events(stream)]).await;
        let (client, recorded) = recorded(&stub.url, 1, None);
        client
            .ground_until(QUERY, deadline())
            .await
            .expect_err("stream failure");
        let [observation] = recorded.observations().try_into().expect("one observation");
        assert_eq!(observation.outcome, Some(Outcome::Failed));
        assert_eq!(observation.usage, want);
    }
}

#[tokio::test]
async fn malformed_tool_results_fail_the_response() {
    for (content, prefix) in [
        (
            r#"[{"type":"web_search_result","title":5}]"#,
            "parse anthropic messages response: parse web_search_tool_result: decode web_search_tool_result content: ",
        ),
        (
            r#"["text"]"#,
            "parse anthropic messages response: parse web_search_tool_result: decode web_search_tool_result content: ",
        ),
        (
            r#"{"type":"web_search_tool_result_error","error_code":7}"#,
            "parse anthropic messages response: parse web_search_tool_result: decode web_search_tool_result error: ",
        ),
    ] {
        let stream = [
            START.to_owned(),
            data(&format!(r#"{{"type":"content_block_start","index":0,"content_block":{{"type":"web_search_tool_result","content":{content}}}}}"#)),
            STOP.to_owned(),
        ]
        .concat();
        let stub = Stub::start(vec![Reply::events(stream)]).await;
        let error = client(&stub.url)
            .ground_until(QUERY, deadline())
            .await
            .expect_err("malformed");
        assert!(Chain(&error).to_string().starts_with(prefix), "{error}");
    }
    let stream = [
        START.to_owned(),
        data(r#"{"type":"content_block_start","index":0,"content_block":{"type":"web_search_tool_result","content":[null,{"type":"other","url":"https://x.example/"},{"type":"web_search_result","url":"https://y.example/"}]}}"#),
        data(r#"{"type":"content_block_start","index":1,"content_block":{"type":"web_search_tool_result","content":{"type":"web_search_tool_result_error","error_code":"  "}}}"#),
        data(r#"{"type":"content_block_start","index":2,"content_block":{"type":"web_search_tool_result","content":"text"}}"#),
        STOP.to_owned(),
    ]
    .concat();
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    let error = client(&stub.url)
        .ground_until(QUERY, deadline())
        .await
        .expect_err("tool failure");
    assert_eq!(
        Chain(&error).to_string(),
        "parse anthropic messages response: anthropic messages web_search tool failed: error_code unknown"
    );
}
