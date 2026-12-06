use std::time::Duration;

use serde_json::json;

use super::{GEMINI_KEY, MODEL, OK_CHUNK, Setup, ask, events, gemini, token_reply, tokens, vertex};
use crate::ai::exchange::tests::support::{Reply, Stub, deadline, http, policy};
use crate::ai::{
    Failure, Generator, Message, Role, Video, VideoProcessing, WebSearch, provider_failure,
    provider_status,
};
use crate::platform::analytics::Provider;
use crate::vertexai::{
    ChunkFailure, Client, CompleteFailure, GeminiSettings, Invalid, ProviderError, RequestFailure,
    VertexSettings,
};

fn grounded_question() -> crate::ai::CompletionRequest {
    let mut request = ask("question");
    request
        .messages
        .insert(0, Message::new(Role::System, "rules"));
    request.web_search = WebSearch::Allowed;
    request
}

#[tokio::test]
async fn gemini_uses_the_api_key_and_server_side_tool_invocations() {
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let (client, recorded) = gemini(&stub.url);
    client
        .complete(&grounded_question(), deadline(), None)
        .await
        .expect("complete");
    let request = stub.captured().remove(0);
    assert_eq!(
        request.target,
        "/v1beta/models/gemini-test-model:streamGenerateContent?alt=sse"
    );
    assert_eq!(request.header("x-goog-api-key"), Some(GEMINI_KEY));
    assert_eq!(request.header("authorization"), None);
    let body = request.json();
    assert_eq!(
        body["toolConfig"],
        json!({"includeServerSideToolInvocations": true})
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"],
        json!({"thinkingLevel": "HIGH"})
    );
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(
        (observation.provider, observation.region.as_str()),
        (Provider::GeminiApi, "")
    );
}

#[tokio::test]
async fn gemini_counts_contents_only() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"totalTokens":17}"#)]).await;
    let (client, recorded) = gemini(&stub.url);
    let counted = client
        .count_input_tokens(&grounded_question(), deadline())
        .await
        .expect("count");
    assert_eq!(counted, 17);
    let request = stub.captured().remove(0);
    assert_eq!(
        request.target,
        "/v1beta/models/gemini-test-model:countTokens"
    );
    assert_eq!(
        String::from_utf8_lossy(&request.body),
        "{\"contents\":[{\"parts\":[{\"text\":\"[APPLICATION INVARIANTS]\\nrules\"}],\"role\":\"user\"},{\"parts\":[{\"text\":\"question\"}],\"role\":\"user\"}]}"
    );
    assert!(recorded.observations().is_empty());
}

#[tokio::test]
async fn vertex_requests_carry_the_tier_and_server_timeout() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, " Priority ");
    client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    let request = stub.captured().remove(0);
    assert_eq!(
        request.target,
        "/v1/projects/test-project/locations/global/publishers/google/models/gemini-test-model:streamGenerateContent?alt=sse"
    );
    assert_eq!(
        request.header("x-vertex-ai-llm-shared-request-type"),
        Some("priority")
    );
    let timeout: u64 = request
        .header("x-server-timeout")
        .and_then(|value| value.parse().ok())
        .expect("timeout");
    assert!((1..=30).contains(&timeout), "{timeout}");
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(
        (observation.provider, observation.region.as_str()),
        (Provider::Vertex, "global")
    );
}

#[tokio::test]
async fn agentic_rejections_expose_the_unsupported_failure() {
    let stub = Stub::start(vec![Reply::json(
        400,
        r#"{"error":{"code":400,"message":"Agentic video processing is not enabled","status":"INVALID_ARGUMENT"}}"#,
    )])
    .await;
    let (client, _) = gemini(&stub.url);
    let mut request = ask("q");
    request.videos = vec![Video {
        processing: VideoProcessing::Agentic,
        ..Video::new("https://youtu.be/J-uSa6gguww")
    }];
    let error = client
        .complete(&request, deadline(), None)
        .await
        .expect_err("rejected");
    assert!(matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::AgenticRejected(_))
    ));
    assert_eq!(
        provider_failure(&error),
        Some(Failure::AgenticVideoUnsupported)
    );
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(400)
    );
}

#[tokio::test]
async fn video_durations_count_each_unique_video_once() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"totalTokens":4321}"#)]).await;
    let (client, _) = gemini(&stub.url);
    let mut request = ask("q");
    request.videos = [
        "https://youtu.be/J-uSa6gguww",
        "https://youtu.be/jNQXAC9IVRw",
        "https://www.youtube.com/watch?v=J-uSa6gguww",
    ]
    .into_iter()
    .map(Video::new)
    .collect();
    let durations = client
        .estimate_video_durations(&request, deadline())
        .await
        .expect("durations");
    assert_eq!(durations, [Duration::from_millis(43_210); 3]);
    assert_eq!(stub.captured().len(), 2);
}

#[tokio::test]
async fn generator_exposes_token_counting_and_video_estimates() {
    let stub = Stub::start(vec![
        Reply::json(200, r#"{"totalTokens":4321}"#),
        Reply::json(200, r#"{"totalTokens":12}"#),
    ])
    .await;
    let (client, _) = gemini(&stub.url);
    let generator: &dyn Generator = &client;
    let mut request = ask("q");
    request.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    let durations = generator
        .video_estimator()
        .expect("estimator")
        .estimate_video_durations(&request, deadline())
        .await
        .expect("durations");
    assert_eq!(durations, [Duration::from_millis(43_210)]);
    let counted = generator
        .input_token_counter()
        .expect("counter")
        .count_input_tokens(&ask("q"), deadline())
        .await
        .expect("count");
    assert_eq!(counted, 12);
}

#[tokio::test]
async fn native_grounding_becomes_normalized_citations() {
    let chunk = json!({"candidates": [{"content": {"parts": [{"text": "grounded"}]}, "finishReason": "STOP",
        "groundingMetadata": {"webSearchQueries": ["a", "b"], "groundingChunks": [
            {"web": {"title": " Source ", "uri": " https://a.example/x "}}, {"web": {"title": "dup", "uri": "https://a.example/x"}}]}}]})
    .to_string();
    let stub = Stub::start(vec![events(&[&chunk])]).await;
    let (client, recorded) = gemini(&stub.url);
    let mut request = ask("q");
    request.web_search = WebSearch::Required;
    let result = client
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    assert_eq!(
        (result.web_search_calls, result.additional_cost_unknown),
        (2, true)
    );
    assert_eq!(result.citations.len(), 1);
    assert_eq!(
        (
            result.citations[0].title.as_str(),
            result.citations[0].url.as_str()
        ),
        ("Source", "https://a.example/x")
    );
    assert_eq!(
        recorded
            .observations()
            .pop()
            .expect("observation")
            .search_requests,
        2
    );
}

#[tokio::test]
async fn static_video_without_video_usage_is_invalid() {
    let chunk = r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3}}"#;
    let stub = Stub::start(vec![events(&[chunk])]).await;
    let (client, _) = gemini(&stub.url);
    let mut request = ask("q");
    request.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    let error = client
        .complete(&request, deadline(), None)
        .await
        .expect_err("invalid");
    assert!(matches!(
        error.failure,
        CompleteFailure::Video(Invalid::StaticVideo)
    ));
    assert_eq!(error.result.text, "ok");
}

#[tokio::test]
async fn oversized_stream_events_fail_without_buffering_the_rest() {
    let body = format!("data: {}", "x".repeat(9 << 20));
    let stub = Stub::start(vec![Reply::events(body)]).await;
    let (client, _) = gemini(&stub.url);
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("too large");
    assert!(matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Request(RequestFailure::StreamTooLarge))
    ));
}

#[tokio::test]
async fn a_terminated_stream_event_over_the_limit_fails() {
    let body = format!("data: {}\n\n", "x".repeat(8 << 20));
    let stub = Stub::start(vec![Reply::events(body)]).await;
    let (client, _) = gemini(&stub.url);
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("too large");
    assert!(
        matches!(
            error.failure,
            CompleteFailure::Stream(ProviderError::Request(RequestFailure::StreamTooLarge))
        ),
        "{:?}",
        error.failure
    );
}

fn vertex_failure(thinking_level: &str, service_tier: &str, project: &str) -> Option<String> {
    let settings = VertexSettings {
        base_url: "",
        project,
        location: "global",
        model: MODEL,
        thinking_level,
        service_tier,
    };
    Client::vertex(
        settings,
        http(),
        policy(1, None),
        tokens("http://127.0.0.1:9"),
    )
    .err()
    .map(|error| error.to_string())
}

fn gemini_failure(api_key: &str, model: &str, thinking_level: &str) -> Option<String> {
    let settings = GeminiSettings {
        base_url: "",
        api_key,
        model,
        thinking_level,
    };
    Client::gemini(settings, http(), policy(1, None))
        .err()
        .map(|error| error.to_string())
}

#[tokio::test]
async fn constructors_reject_invalid_settings_before_any_request() {
    let thinking = "vertex ai thinking level must be low, medium, or high";
    assert_eq!(vertex_failure("max", "", "p").as_deref(), Some(thinking));
    assert_eq!(
        vertex_failure("low", "flex", "p").as_deref(),
        Some("vertex ai service tier must be standard or priority")
    );
    assert_eq!(
        vertex_failure("low", "", " ").as_deref(),
        Some("vertex ai project is required")
    );
    assert_eq!(vertex_failure(" MEDIUM ", " Standard ", "p"), None);
    assert_eq!(
        gemini_failure(" ", MODEL, "").as_deref(),
        Some("gemini api key is required")
    );
    assert_eq!(
        gemini_failure(GEMINI_KEY, "", "").as_deref(),
        Some("gemini api model is required")
    );
    assert_eq!(
        gemini_failure(GEMINI_KEY, MODEL, "max").as_deref(),
        Some(thinking)
    );
}

async fn null_candidate_case(
    chunks: &[&str],
) -> (Option<String>, crate::ai::CompletionResult, usize) {
    let stub = Stub::start(vec![events(chunks)]).await;
    let (client, _) = gemini(&stub.url);
    let outcome = client.complete(&ask("q"), deadline(), None).await;
    let attempts = stub.captured().len();
    match outcome {
        Ok(result) => (None, result, attempts),
        Err(error) => {
            let invalid = matches!(error.failure, CompleteFailure::Validate(_));
            let text = invalid.then(|| error.to_string());
            (text, *error.result, attempts)
        }
    }
}

#[tokio::test]
async fn null_candidates_end_as_invalid_responses() {
    let metadata = r#"{"modelVersion":"observed-model","usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":2,"totalTokenCount":7}}"#;
    let prefix = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"partial"}]}}]}"#;
    let stop = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":" answer"}]},"finishReason":"STOP"}]}"#;
    let null = r#"{"candidates":[null]}"#;
    for (chunks, invalid, text) in [
        (vec![metadata, null], true, ""),
        (vec![metadata, prefix, null], true, "partial"),
        (vec![metadata, prefix, stop], false, "partial answer"),
    ] {
        let (failure, result, attempts) = null_candidate_case(&chunks).await;
        assert_eq!((failure.is_some(), attempts), (invalid, 1), "{failure:?}");
        assert_eq!(result.text, text);
        assert_eq!(result.model, "observed-model");
        assert_eq!(
            (result.usage.input, result.usage.output, result.usage.total),
            (5, 2, 7)
        );
    }
}

#[tokio::test]
async fn priority_tier_reaches_every_request_path() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![
        events(&[OK_CHUNK]),
        Reply::json(200, r#"{"totalTokens":17}"#),
        Reply::json(200, r#"{"totalTokens":4321}"#),
    ])
    .await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, _) = vertex(&setup, "priority");
    let mut request = ask("q");
    client
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    client
        .count_input_tokens(&request, deadline())
        .await
        .expect("count");
    request.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    client
        .estimate_video_durations(&request, deadline())
        .await
        .expect("durations");
    let tiers: Vec<Option<String>> = stub
        .captured()
        .iter()
        .map(|request| {
            request
                .header("x-vertex-ai-llm-shared-request-type")
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(tiers, vec![Some("priority".to_owned()); 3]);
    assert_eq!(token.captured().len(), 1);
}

#[tokio::test]
async fn video_durations_are_counted_concurrently() {
    let stub = Stub::start(vec![
        Reply::stall("application/json"),
        Reply::stall("application/json"),
    ])
    .await;
    let (client, _) = gemini(&stub.url);
    let mut request = ask("q");
    request.videos = [
        "https://youtu.be/J-uSa6gguww",
        "https://youtu.be/jNQXAC9IVRw",
    ]
    .into_iter()
    .map(Video::new)
    .collect();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
    client
        .estimate_video_durations(&request, deadline)
        .await
        .expect_err("both counts stall");
    assert_eq!(stub.captured().len(), 2);
}

#[tokio::test]
async fn long_crlf_framed_streams_are_split_in_order() {
    let chunks: Vec<String> = (0..20_000)
        .map(|index| {
            format!(
                r#"{{"candidates":[{{"content":{{"parts":[{{"text":"{}"}}]}}}}]}}"#,
                index % 10
            )
        })
        .chain(std::iter::once(OK_CHUNK.to_owned()))
        .collect();
    let stub = Stub::start(vec![Reply::events(super::framed(&chunks))]).await;
    let (client, _) = gemini(&stub.url);
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    let expected = format!("{}ok", "0123456789".repeat(2_000));
    assert_eq!(result.text, expected);
}

fn counted_chunk(prompt_tokens: &str) -> String {
    format!(
        r#"{{"candidates":[{{"content":{{"parts":[{{"text":"ok"}}]}},"finishReason":"STOP"}}],"usageMetadata":{{"promptTokenCount":{prompt_tokens},"candidatesTokenCount":1e1,"totalTokenCount":-0,"thoughtsTokenCount":2E0,"promptTokensDetails":[{{"modality":"VIDEO","tokenCount":3e1}}]}}}}"#
    )
}

#[tokio::test]
async fn integral_token_counts_are_accepted_in_any_json_number_form() {
    for (prompt_tokens, expected) in [("3.0", 3), ("-0", 0), ("2.147483647e9", 2_147_483_647)] {
        let stub = Stub::start(vec![events(&[&counted_chunk(prompt_tokens)])]).await;
        let (client, _) = gemini(&stub.url);
        let result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("integral counts");
        let usage = result.usage;
        assert_eq!(
            (
                usage.input,
                usage.output,
                usage.total,
                usage.reasoning_output
            ),
            (expected, 10, 0, 2),
            "{prompt_tokens}"
        );
    }
    let stub = Stub::start(vec![Reply::json(200, r#"{"totalTokens":1.2e1}"#)]).await;
    let (client, _) = gemini(&stub.url);
    let counted = client
        .count_input_tokens(&ask("q"), deadline())
        .await
        .expect("integral count");
    assert_eq!(counted, 12);
}

#[tokio::test]
async fn fractional_or_out_of_range_token_counts_are_rejected() {
    for prompt_tokens in ["1.5", "2147483648", "-2147483649", "1e-3", "\"5\"", "1e300"] {
        let stub = Stub::start(vec![events(&[&counted_chunk(prompt_tokens)])]).await;
        let (client, _) = gemini(&stub.url);
        let error = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect_err("not an int32");
        assert!(
            matches!(
                error.failure,
                CompleteFailure::Stream(ProviderError::Request(RequestFailure::Chunk(
                    ChunkFailure::Shape
                )))
            ),
            "{prompt_tokens}: {error:?}"
        );
    }
}

#[tokio::test]
async fn error_codes_outside_the_http_range_keep_the_response_status() {
    for (code, expected) in [("-5", 503), ("70000", 503), ("0", 503), ("429", 429)] {
        let body = format!(r#"{{"error":{{"code":{code},"status":"UNAVAILABLE"}}}}"#);
        let stub = Stub::start(vec![Reply::json(503, &body)]).await;
        let (client, _) = gemini(&stub.url);
        let error = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect_err("status");
        assert_eq!(
            provider_status(&error).map(|status| status.status),
            Some(expected),
            "{code}"
        );
    }
}

#[tokio::test]
async fn mixed_separators_split_at_the_earliest_blank_line() {
    let first = r#"{"candidates":[{"content":{"parts":[{"text":"x"}]}}]}"#;
    let last = r#"{"candidates":[{"content":{"parts":[{"text":"y"}]},"finishReason":"STOP"}]}"#;
    let body = format!("data: {first}\r\n\r\ndata: {first}\r\n\r\ndata: {last}\n\n");
    let stub = Stub::start(vec![Reply::events(body)]).await;
    let (client, _) = gemini(&stub.url);
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("three events");
    assert_eq!(result.text, "xxy");
}
