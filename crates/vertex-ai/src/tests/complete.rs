use std::time::Duration;

use chatbot_observability::analytics::Provider;
use gemini::DecodeError;
use serde_json::json;

use super::{GEMINI_KEY, MODEL, OK_CHUNK, Setup, ask, events, gemini, token_reply, tokens, vertex};
use crate::{
    Client, CompleteFailure, CountError, GeminiSettings, Invalid, ProviderError, RequestFailure,
    VertexSettings,
};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline, http, policy};
use chatbot_provider::ai::{
    Failure, Generator, Message, Role, Video, VideoProcessing, WebSearch, provider_failure,
    provider_status,
};

fn grounded_question() -> chatbot_provider::ai::CompletionRequest {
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
async fn a_token_count_without_a_positive_total_is_invalid() {
    for body in ["null", "{}", r#"{"totalTokens":0}"#] {
        let stub = Stub::start(vec![Reply::json(200, body)]).await;
        let (client, _) = gemini(&stub.url);
        let counted = client.count_input_tokens(&ask("q"), deadline()).await;
        assert!(
            matches!(counted, Err(CountError::Invalid)),
            "{body}: {counted:?}"
        );
    }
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
async fn image_search_tool_calls_count_as_search_requests() {
    let chunk = json!({"candidates": [{"finishReason": "STOP", "content": {"parts": [
        {"toolCall": {"toolType": "GOOGLE_SEARCH_IMAGE", "args": {"queries": ["cat", "kitten"]}}},
        {"text": "grounded"}]}}]})
    .to_string();
    let stub = Stub::start(vec![events(&[&chunk])]).await;
    let (client, recorded) = gemini(&stub.url);
    let mut request = ask("q");
    request.web_search = WebSearch::Allowed;
    let result = client
        .complete(&request, deadline(), None)
        .await
        .expect("complete");
    assert_eq!(
        (result.web_search_calls, result.additional_cost_unknown),
        (2, true)
    );
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(observation.search_requests, 2);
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
) -> (
    Option<String>,
    chatbot_provider::ai::CompletionResult,
    usize,
) {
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
                    DecodeError::Shape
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

#[tokio::test]
async fn partial_metadata_is_not_billed_as_complete_or_mistaken_for_an_explicit_zero() {
    for (usage, complete, total) in [
        (json!({"totalTokenCount":157}), false, 157),
        (
            json!({"candidatesTokenCount":4,"thoughtsTokenCount":2,"toolUsePromptTokenCount":3}),
            false,
            129,
        ),
        (
            json!({"promptTokenCount":0,"candidatesTokenCount":4,"thoughtsTokenCount":2}),
            true,
            6,
        ),
        (
            json!({"promptTokenCount":10,"candidatesTokenCount":2,"totalTokenCount":18}),
            true,
            18,
        ),
    ] {
        let response = json!({"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":usage});
        let stub = Stub::start(vec![events(&[&response.to_string()])]).await;
        let (client, recorded) = gemini(&stub.url);
        let mut result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("answer");
        assert_eq!(result.usage_reported, complete);
        assert_eq!(recorded.observations()[0].usage.reported, complete);
        if result.needs_input_count() {
            result.apply_input_count(120);
        }
        assert_eq!(result.usage.total, total);
    }
}

#[tokio::test]
async fn an_agentic_error_inside_a_successful_stream_is_not_a_safe_static_fallback() {
    let search = r#"{"candidates":[{"content":{"parts":[{"toolCall":{"toolType":"GOOGLE_SEARCH_WEB","args":{"queries":["q"]}}}]}}]}"#;
    let refused = r#"{"error":{"code":400,"message":"Agentic video processing is not enabled","status":"INVALID_ARGUMENT"}}"#;
    let stub = Stub::start(vec![events(&[search, refused]), events(&[OK_CHUNK])]).await;
    let (client, _) = gemini(&stub.url);
    let mut request = ask("q");
    request.videos = vec![Video {
        processing: VideoProcessing::Agentic,
        ..Video::new("https://youtu.be/J-uSa6gguww")
    }];
    let error = client
        .complete(&request, deadline(), None)
        .await
        .expect_err("stream error");
    assert_eq!(provider_status(&error).map(|s| s.status), Some(400));
    assert_eq!(provider_failure(&error), None);
    assert_eq!(stub.captured().len(), 1);
}

#[tokio::test]
async fn usage_metadata_accumulates_only_present_fields_including_explicit_zero() {
    for input in [0, 50] {
        let initial = json!({"usageMetadata":{"promptTokenCount":input,"thoughtsTokenCount":11,"toolUsePromptTokenCount":6}});
        let middle = r#"{"usageMetadata":{"candidatesTokenCount":7,"cachedContentTokenCount":3}}"#;
        let final_chunk = r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"thoughtsTokenCount":0,"trafficType":"ON_DEMAND"}}"#;
        let stub = Stub::start(vec![events(&[&initial.to_string(), middle, final_chunk])]).await;
        let (client, recorded) = gemini(&stub.url);
        let result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("result");
        assert!(!result.needs_input_count());
        assert!(result.usage_reported);
        assert_eq!(result.usage.input, input);
        assert_eq!(result.usage.output, 7);
        assert_eq!(result.usage.total, input + 13);
        assert_eq!(result.usage.cached_input, 3);
        assert_eq!(result.usage.reasoning_output, 0);
        let observed = recorded.observations().pop().expect("meter");
        assert!(observed.usage.reported);
        assert_eq!(
            (observed.usage.input, observed.usage.output),
            (input + 6, 7)
        );
    }
}

#[tokio::test]
async fn a_streamed_400_without_text_or_usage_is_still_an_uncertain_generation() {
    let refusal = r#"{"error":{"code":400,"status":"INVALID_ARGUMENT"}}"#;
    let stub = Stub::start(vec![events(&[refusal])]).await;
    let (client, recorded) = gemini(&stub.url);
    let error = client
        .generate(&ask("q"), deadline(), None)
        .await
        .expect_err("stream");
    assert_eq!(provider_status(&error).map(|s| s.status), Some(400));
    assert!(!error.rejected());
    assert!(error.result.additional_cost_unknown);
    assert!(recorded.observations()[0].additional_cost_unknown);
    assert_eq!(stub.captured().len(), 1);
}

#[tokio::test]
async fn an_intermediate_total_must_cover_later_components_without_counting_cached_input_twice() {
    for (initial_total, expected, derived) in [(100, 107, true), (120, 120, false)] {
        let initial =
            json!({"usageMetadata":{"promptTokenCount":100,"totalTokenCount":initial_total}});
        let last = r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"candidatesTokenCount":7,"cachedContentTokenCount":20}}"#;
        let stub = Stub::start(vec![events(&[&initial.to_string(), last])]).await;
        let (client, _) = gemini(&stub.url);
        let result = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("answer");
        assert_eq!(result.usage.total, expected);
        assert_eq!(result.usage_fields.total_derived, derived);
        assert!(result.usage_reported);
    }
}

#[tokio::test]
async fn sse_comments_metadata_multiline_data_and_mixed_delimiters_are_parsed() {
    let body = concat!(
        ": keep-alive\r\n\n",
        "event: message\nid: 1\nretry: 1000\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"he\"}]}}]}\n\r\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"llo\"}]},\r\n",
        "data: \"finishReason\":\"STOP\"}]}\r\n\n",
    );
    let stub = Stub::start(vec![Reply::events(body)]).await;
    let (client, _) = gemini(&stub.url);
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("standard sse stream");
    assert_eq!(result.text, "hello");
}

#[tokio::test]
async fn malformed_non_null_error_field_fails_with_shape_error() {
    let stub = Stub::start(vec![events(&[r#"{"error":"unexpected"}"#])]).await;
    let (client, _) = gemini(&stub.url);
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("malformed error shape");
    assert!(
        matches!(
            error.failure,
            CompleteFailure::Stream(ProviderError::Request(RequestFailure::Chunk(
                DecodeError::Shape
            )))
        ),
        "{error:?}"
    );
}
