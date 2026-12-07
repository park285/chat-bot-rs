use std::time::Duration;

use tokio::time::Instant;

use super::support::{Fixture, Reply, events, json, policy, response, stream, stream_headers};
use crate::ai::{
    CompletionRequest, CompletionResult, Failure, GenerationError, Generator, Message, Role, Video,
    is_deadline_exceeded, provider_failure, provider_status, provider_transport,
};
use crate::openaicompat::{Error, Provider};
use crate::platform::analytics::Outcome;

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

fn chat_success() -> String {
    events(&[
        (
            "",
            r#"{"id":"c1","model":"deepseek-chat","choices":[{"index":0,"delta":{"content":"hi there"}}]}"#,
        ),
        (
            "",
            r#"{"id":"c1","model":"deepseek-chat","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        ),
        (
            "",
            r#"{"id":"c1","model":"deepseek-chat","choices":[],"usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18,"completion_tokens_details":{"reasoning_tokens":3}}}"#,
        ),
        ("", "[DONE]"),
    ])
}

fn success(provider: Provider) -> Vec<u8> {
    stream(&match provider {
        Provider::OpenAiResponses => responses_success(),
        Provider::DeepSeekChatCompletions => chat_success(),
    })
}

async fn retries_after_unavailable(provider: Provider) {
    let unavailable = response(
        503,
        &[("Content-Type", "application/json"), ("Retry-After", "1")],
        UNAVAILABLE.as_bytes(),
    );
    let fixture = Fixture::new(
        provider,
        policy(3, None),
        vec![Reply::Full(unavailable), Reply::Full(success(provider))],
    )
    .await;
    let started = Instant::now();
    let result = fixture
        .client
        .complete(&request(), super::support::deadline())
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

async fn hedge_replaces_silent_attempt(provider: Provider) {
    let fixture = Fixture::new(
        provider,
        policy(3, Some(HEDGE_AFTER)),
        vec![
            Reply::Stall(stream_headers()),
            Reply::Full(success(provider)),
        ],
    )
    .await;
    let result = fixture
        .client
        .complete(&request(), super::support::deadline())
        .await
        .expect("completion");
    assert_eq!(result.text, "hi there");
    assert_eq!(fixture.server.requests().len(), 2);
    let mut outcomes = fixture.observed.outcomes();
    outcomes.sort_by_key(|outcome| outcome.as_str());
    assert_eq!(outcomes, [Outcome::Canceled, Outcome::Succeeded]);
}

async fn bad_request_is_final(provider: Provider) {
    let fixture = Fixture::new(
        provider,
        policy(3, None),
        vec![
            Reply::Full(json(400, BAD_REQUEST)),
            Reply::Full(success(provider)),
        ],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), super::support::deadline())
        .await
        .expect_err("bad request");
    assert!(matches!(error, Error::Status(_)));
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
async fn responses_retry_after_unavailable() {
    retries_after_unavailable(Provider::OpenAiResponses).await;
}

#[tokio::test]
async fn chat_retry_after_unavailable() {
    retries_after_unavailable(Provider::DeepSeekChatCompletions).await;
}

#[tokio::test]
async fn responses_hedge_replaces_silent_attempt() {
    hedge_replaces_silent_attempt(Provider::OpenAiResponses).await;
}

#[tokio::test]
async fn chat_hedge_replaces_silent_attempt() {
    hedge_replaces_silent_attempt(Provider::DeepSeekChatCompletions).await;
}

#[tokio::test]
async fn responses_bad_request_is_final() {
    bad_request_is_final(Provider::OpenAiResponses).await;
}

#[tokio::test]
async fn chat_bad_request_is_final() {
    bad_request_is_final(Provider::DeepSeekChatCompletions).await;
}

#[tokio::test]
async fn silent_headers_become_timeout_transport_error() {
    let mut silent = policy(1, None);
    silent.header_timeout = Duration::from_millis(100);
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        silent,
        vec![Reply::Stall(Vec::new())],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), super::support::deadline())
        .await
        .expect_err("header timeout");
    assert!(matches!(error, Error::Transport(_)));
    assert!(provider_transport(&error).is_some_and(crate::ai::TransportError::is_timeout));
    assert_eq!(fixture.observed.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn deadline_ends_streaming_attempt() {
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        policy(1, None),
        vec![Reply::Stall(stream_headers())],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), Instant::now() + Duration::from_millis(150))
        .await
        .expect_err("deadline");
    assert!(matches!(error, Error::Deadline));
    assert!(error.is_deadline());
    assert_eq!(fixture.observed.outcomes(), [Outcome::Failed]);
    let wrapped = GenerationError::new(CompletionResult::default(), error);
    assert!(is_deadline_exceeded(&wrapped));
}

#[tokio::test]
async fn image_generation_is_not_hedged() {
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        policy(3, Some(HEDGE_AFTER)),
        vec![Reply::Stall(stream_headers()), Reply::Full(json(500, "{}"))],
    )
    .await;
    let request = crate::ai::ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..crate::ai::ImageGenerationRequest::default()
    };
    let error = fixture
        .client
        .generate_image(&request, Instant::now() + Duration::from_secs(1))
        .await
        .expect_err("deadline");
    assert!(matches!(error, Error::Deadline));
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
        Provider::OpenAiResponses,
        policy(3, Some(HEDGE_AFTER)),
        vec![
            Reply::Full(unavailable),
            Reply::Full(success(Provider::OpenAiResponses)),
        ],
    )
    .await;
    let single = CompletionRequest {
        disable_retries: true,
        ..request()
    };
    let error = fixture
        .client
        .complete(&single, super::support::deadline())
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
        Provider::OpenAiResponses,
        policy(3, Some(HEDGE_AFTER)),
        vec![
            Reply::Stall(stream_headers()),
            Reply::Full(success(Provider::OpenAiResponses)),
        ],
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
    let fixture = Fixture::new(Provider::OpenAiResponses, policy(1, None), Vec::new()).await;
    let generator: &dyn Generator = &fixture.client;
    assert!(generator.video_estimator().is_none());
    let mut request = request();
    request.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    let error = generator
        .input_token_counter()
        .expect("counter")
        .count_input_tokens(&request, super::support::deadline())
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
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        policy(1, None),
        vec![Reply::Full(rejected)],
    )
    .await;
    let generator: &dyn Generator = &fixture.client;
    let error = generator
        .generate(
            &request(),
            super::support::deadline(),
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
