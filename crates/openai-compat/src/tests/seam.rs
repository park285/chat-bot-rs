use std::assert_matches;
use std::time::Duration;

use chatbot_observability::analytics::Outcome;
use tokio::time::Instant;

use crate::Error;
use crate::fixture::{Fixture, Reply, events, json, policy, response, stream, stream_headers};
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Failure, GenerationError, Generator, Message, Role, Video,
    is_deadline_exceeded, provider_failure, provider_status, provider_transport,
};

const HEDGE_AFTER: Duration = Duration::from_millis(80);
const UNAVAILABLE: &str =
    r#"{"error":{"message":"overloaded","type":"server_error","code":"overloaded"}}"#;
const BAD_REQUEST: &str = r#"{"error":{"message":"bad","type":"invalid_request_error","code":"invalid_value","param":"input"}}"#;

fn request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, "hello")],
        ..CompletionRequest::default()
    }
}

fn responses_success() -> String {
    let completed = r#"{"type":"response.completed","response":{"id":"resp_1","model":"gpt-5.4-mini","status":"completed","usage":{"input_tokens":11,"output_tokens":7,"total_tokens":18,"output_tokens_details":{"reasoning_tokens":3}},"output":[{"type":"message","status":"completed","content":[{"type":"output_text","text":"hi there"}]}]}}"#;
    events(&[
        ("response.created", r#"{"type":"response.created"}"#),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"hi there"}"#,
        ),
        ("response.completed", completed),
    ])
}

fn success() -> Vec<u8> {
    stream(&responses_success())
}

#[tokio::test]
async fn retries_after_unavailable() {
    let unavailable = response(
        503,
        &[("Content-Type", "application/json"), ("Retry-After", "1")],
        UNAVAILABLE.as_bytes(),
    );
    let fixture = Fixture::new(
        policy(3, None),
        vec![Reply::Full(unavailable), Reply::Full(success())],
    )
    .await;
    let started = Instant::now();
    let result = fixture
        .client
        .complete(&request(), crate::fixture::deadline())
        .await
        .expect("completion");
    let waited = started.elapsed() >= Duration::from_secs(1);
    let observations: Vec<_> = fixture
        .observed
        .taken()
        .iter()
        .map(|observation| (observation.outcome, observation.usage.reasoning_output))
        .collect();
    assert_eq!(
        (
            waited,
            result.text.as_str(),
            result.usage.reasoning_output,
            fixture.server.requests().len()
        ),
        (true, "hi there", 3, 2)
    );
    assert_eq!(
        observations,
        [(Some(Outcome::Failed), 0), (Some(Outcome::Succeeded), 3)]
    );
}

#[tokio::test]
async fn hedge_replaces_silent_attempt() {
    let fixture = Fixture::new(
        policy(3, Some(HEDGE_AFTER)),
        vec![Reply::Stall(Vec::new()), Reply::Full(success())],
    )
    .await;
    let result = fixture
        .client
        .complete(&request(), crate::fixture::deadline())
        .await
        .expect("completion");
    assert_eq!(result.text, "hi there");
    assert_eq!(fixture.server.requests().len(), 2);
    let mut outcomes = fixture.observed.outcomes();
    outcomes.sort_by_key(Outcome::into_str);
    assert_eq!(outcomes, [Outcome::Canceled, Outcome::Succeeded]);
}

#[tokio::test]
async fn bad_request_is_final() {
    let fixture = Fixture::new(
        policy(3, None),
        vec![Reply::Full(json(400, BAD_REQUEST)), Reply::Full(success())],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), crate::fixture::deadline())
        .await
        .expect_err("bad request");
    assert_matches!(error, Error::Status(_));
    let status = provider_status(&error).expect("status error");
    assert_eq!(
        (
            status.status,
            status.code.as_deref(),
            status.param.as_deref(),
            fixture.server.requests().len(),
            fixture.observed.outcomes()
        ),
        (
            400,
            Some("invalid_value"),
            Some("input"),
            1,
            vec![Outcome::Failed]
        )
    );
}

#[tokio::test]
async fn silent_headers_become_timeout_transport_error() {
    let mut silent = policy(1, None);
    silent.header_timeout = Duration::from_millis(100);
    let fixture = Fixture::new(silent, vec![Reply::Stall(Vec::new())]).await;
    let error = fixture
        .client
        .complete(&request(), crate::fixture::deadline())
        .await
        .expect_err("header timeout");
    assert_matches!(error, Error::Transport(_));
    assert!(
        provider_transport(&error).is_some_and(chatbot_provider::ai::TransportError::is_timeout)
    );
    assert_eq!(fixture.observed.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn deadline_ends_streaming_attempt() {
    let fixture = Fixture::new(policy(1, None), vec![Reply::Stall(stream_headers())]).await;
    let error = fixture
        .client
        .complete(&request(), Instant::now() + Duration::from_millis(150))
        .await
        .expect_err("deadline");
    assert_matches!(error, Error::Deadline);
    assert!(error.is_deadline());
    assert_eq!(fixture.observed.outcomes(), [Outcome::Failed]);
    let wrapped = GenerationError::new(CompletionResult::default(), error);
    assert!(is_deadline_exceeded(&wrapped));
}

#[tokio::test]
async fn image_generation_is_not_hedged() {
    let fixture = Fixture::new(
        policy(3, Some(HEDGE_AFTER)),
        vec![Reply::Stall(stream_headers()), Reply::Full(json(500, "{}"))],
    )
    .await;
    let request = chatbot_provider::ai::ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..chatbot_provider::ai::ImageGenerationRequest::default()
    };
    let error = fixture
        .client
        .generate_image(&request, Instant::now() + Duration::from_secs(1))
        .await
        .expect_err("deadline");
    assert_matches!(error, Error::Deadline);
    assert_eq!(fixture.server.requests().len(), 1);
}

#[tokio::test]
async fn requests_that_disable_retries_get_one_attempt() {
    let unavailable = response(
        503,
        &[("Content-Type", "application/json"), ("Retry-After", "1")],
        UNAVAILABLE.as_bytes(),
    );
    let fixture = Fixture::new(
        policy(3, Some(HEDGE_AFTER)),
        vec![Reply::Full(unavailable), Reply::Full(success())],
    )
    .await;
    let single = CompletionRequest {
        disable_retries: true,
        ..request()
    };
    let error = fixture
        .client
        .complete(&single, crate::fixture::deadline())
        .await
        .expect_err("unavailable");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(503)
    );
    assert_eq!(fixture.server.requests().len(), 1);
}

#[tokio::test]
async fn requests_that_disable_retries_are_not_hedged() {
    let fixture = Fixture::new(
        policy(3, Some(HEDGE_AFTER)),
        vec![Reply::Stall(stream_headers()), Reply::Full(success())],
    )
    .await;
    let single = CompletionRequest {
        disable_retries: true,
        ..request()
    };
    let error = fixture
        .client
        .complete(&single, Instant::now() + Duration::from_millis(400))
        .await
        .expect_err("deadline");
    assert!(error.is_deadline());
    assert_eq!(fixture.server.requests().len(), 1);
}

#[tokio::test]
async fn generator_counts_input_tokens_but_estimates_no_videos() {
    let fixture = Fixture::new(policy(1, None), Vec::new()).await;
    let generator: &dyn Generator = &fixture.client;
    assert!(generator.video_estimator().is_none());
    let mut request = request();
    request.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    let error = generator
        .input_token_counter()
        .expect("counter")
        .count_input_tokens(&request, crate::fixture::deadline())
        .await
        .expect_err("video");
    assert_eq!(
        provider_failure(error.as_ref()),
        Some(Failure::VideoInputUnsupported)
    );
}

#[tokio::test]
async fn generator_threads_the_operation_and_keeps_the_provider_status() {
    let rejected = response(
        400,
        &[("Content-Type", "application/json")],
        BAD_REQUEST.as_bytes(),
    );
    let fixture = Fixture::new(policy(1, None), vec![Reply::Full(rejected)]).await;
    let generator: &dyn Generator = &fixture.client;
    let error = generator
        .generate(
            &request(),
            crate::fixture::deadline(),
            Some("context_memory"),
        )
        .await
        .expect_err("bad request");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(400)
    );
    let operations: Vec<_> = fixture
        .observed
        .taken()
        .into_iter()
        .map(|observation| observation.operation)
        .collect();
    assert_eq!(operations, ["context_memory"]);
}

#[tokio::test]
async fn hedged_deadline_preserves_partial_usage_over_empty_hedge() {
    let completed = r#"{"type":"response.completed","response":{"id":"resp_1","model":"gpt-5.4-mini","status":"completed","usage":{"input_tokens":19,"output_tokens":6,"total_tokens":25},"output":[{"type":"message","status":"completed","content":[{"type":"output_text","text":"partial"}]}]}}"#;
    let partial_stream = [
        stream_headers(),
        events(&[
            ("response.created", r#"{"type":"response.created"}"#),
            ("response.completed", completed),
        ])
        .into_bytes(),
    ]
    .concat();
    let fixture = Fixture::new(
        policy(2, Some(Duration::from_millis(50))),
        vec![Reply::Stall(partial_stream), Reply::Stall(Vec::new())],
    )
    .await;
    let generator: &dyn Generator = &fixture.client;
    let error = generator
        .generate(
            &request(),
            Instant::now() + Duration::from_millis(300),
            None,
        )
        .await
        .expect_err("deadline");
    assert!(is_deadline_exceeded(&error));
    assert_eq!(error.result.usage.input, 19);
    assert_eq!(error.result.usage.output, 6);
}
