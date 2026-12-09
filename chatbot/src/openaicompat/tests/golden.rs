use super::support::{Fixture, Reply, deadline, policy, response};
use crate::ai::{CompletionRequest, Failure, Message, Role, provider_failure, provider_status};
use crate::openaicompat::Provider;

fn chat_request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, "hello")],
        ..CompletionRequest::default()
    }
}

#[tokio::test]
async fn openaicompat_rejects_malformed_chat_chunks() {
    let malformed_streams = [
        "data: {broken\n\n",
        "data: {\"id\":\"a\",\"choices\":[null]}\n\n",
        "data: {\"id\":\"a\",\"id\":\"b\",\"choices\":[]}\n\n",
        "data: {\"id\":\"a\",\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\ndata: {\"id\":\"b\",\"choices\":[{\"delta\":{\"content\":\"y\"}}]}\n\n",
    ];
    for body in malformed_streams {
        let fixture = Fixture::new(
            Provider::DeepSeekChatCompletions,
            policy(1, None),
            vec![Reply::Full(response(
                200,
                &[("Content-Type", "text/event-stream")],
                body.as_bytes(),
            ))],
        )
        .await;
        let error = fixture
            .client
            .complete(&chat_request(), deadline())
            .await
            .expect_err("malformed chunk");
        assert_eq!(
            provider_failure(&error),
            Some(Failure::MalformedProviderEnvelope),
            "{body}: {error}"
        );
    }
}

#[tokio::test]
async fn openaicompat_reports_stream_error_events() {
    let fixture = Fixture::new(
        Provider::DeepSeekChatCompletions,
        policy(1, None),
        vec![Reply::Full(response(
            200,
            &[("Content-Type", "text/event-stream")],
            b"data: {\"error\":{\"message\":\"boom\"}}\n\n",
        ))],
    )
    .await;
    let error = fixture
        .client
        .complete(&chat_request(), deadline())
        .await
        .expect_err("stream error");
    assert_eq!(provider_failure(&error), Some(Failure::StreamFailed));
}

#[tokio::test]
async fn openaicompat_reports_non_200_and_non_object_error_bodies() {
    for (status, body) in [
        (201_u16, r#"{"error":"plain"}"#),
        (500_u16, r#"{"error":"not-an-object"}"#),
    ] {
        let fixture = Fixture::new(
            Provider::OpenAiResponses,
            policy(1, None),
            vec![Reply::Full(response(
                status,
                &[("Content-Type", "application/json")],
                body.as_bytes(),
            ))],
        )
        .await;
        let error = fixture
            .client
            .complete(&chat_request(), deadline())
            .await
            .expect_err("status error");
        assert_eq!(provider_status(&error).map(|s| s.status), Some(status));
    }
}
