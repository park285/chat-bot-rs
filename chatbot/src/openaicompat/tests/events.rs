use super::support::{Fixture, Reply, deadline, events, policy, stream};
use crate::ai::{CompletionRequest, ImageGenerationRequest, InputImage, Message, Role};
use crate::openaicompat::{Error, Malformed, Provider};

fn request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, "hello")],
        ..CompletionRequest::default()
    }
}

fn completed(output: &str) -> Vec<u8> {
    let payload = format!(
        r#"{{"type":"response.completed","response":{{"model":"gpt-5.4-mini","status":"completed","usage":{{"input_tokens":4,"output_tokens":2,"total_tokens":6}},"output":{output}}}}}"#
    );
    stream(&events(&[("response.completed", &payload)]))
}

fn edit_request() -> ImageGenerationRequest {
    ImageGenerationRequest {
        prompt: "edit".to_owned(),
        model: Some("gpt-image-2".to_owned()),
        input_images: vec![InputImage {
            data: b"\x89PNG\r\n\x1a\nimage".to_vec().into(),
            mime_type: "image/png".to_owned(),
            detail: String::new(),
        }],
        ..ImageGenerationRequest::default()
    }
}

#[tokio::test]
async fn unhandled_and_headerless_failure_events_tolerate_malformed_unused_fields() {
    let body = stream(&events(&[
        (
            "response.created",
            r#"{"type":"response.created","response":{"model":123,"output":"bad"}}"#,
        ),
        (
            "",
            r#"{"type":"response.failed","response":{"model":123,"error":{"code":"server_error"}}}"#,
        ),
    ]));
    let malformed = completed(r#""not-an-array""#);
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        policy(1, None),
        vec![Reply::Full(body), Reply::Full(malformed)],
    )
    .await;
    let first = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("headerless stream failure");
    assert!(
        matches!(first, Error::StreamFailed(ref message) if message.contains("server_error")),
        "{first:?}"
    );
    let second = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("malformed completed");
    assert!(matches!(second, Error::Malformed(Malformed::Completed)));
}

#[tokio::test]
async fn chat_error_chunk_with_numeric_code_reports_stream_failure() {
    let payload = stream(&events(&[(
        "",
        r#"{"code":429,"error":{"message":"rate limit","code":"rate_limit_exceeded"}}"#,
    )]));
    let fixture = Fixture::new(
        Provider::DeepSeekChatCompletions,
        policy(1, None),
        vec![Reply::Full(payload)],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("chat stream failure");
    assert!(
        matches!(error, Error::StreamFailed(ref message) if message.contains("rate_limit_exceeded")),
        "{error:?}"
    );
}

#[tokio::test]
async fn edit_b64_json_rejects_non_string_on_completed_and_tolerates_ignored_events() {
    let ignored_then_fail = stream(&events(&[
        (
            "image_edit.partial",
            r#"{"type":"image_edit.partial","b64_json":[1,2]}"#,
        ),
        (
            "error",
            r#"{"type":"error","code":"server_error","b64_json":[1,2]}"#,
        ),
    ]));
    let bad_completed = stream(&events(&[(
        "image_edit.completed",
        r#"{"type":"image_edit.completed","b64_json":[1,2]}"#,
    )]));
    let fixture = Fixture::new(
        Provider::OpenAiResponses,
        policy(1, None),
        vec![Reply::Full(ignored_then_fail), Reply::Full(bad_completed)],
    )
    .await;
    let first = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect_err("stream failure");
    assert!(
        matches!(first, Error::StreamFailed(ref message) if message.contains("server_error")),
        "{first:?}"
    );
    let second = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect_err("malformed b64_json");
    assert!(matches!(second, Error::Malformed(Malformed::Image)));
}
