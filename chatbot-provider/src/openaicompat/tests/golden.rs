use crate::ai::{CompletionRequest, Message, Role, provider_status};
use crate::openaicompat::fixture::{Fixture, Reply, deadline, policy, response};

fn chat_request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, "hello")],
        ..CompletionRequest::default()
    }
}

#[tokio::test]
async fn openaicompat_reports_non_200_and_non_object_error_bodies() {
    for (status, body) in [
        (201_u16, r#"{"error":"plain"}"#),
        (500_u16, r#"{"error":"not-an-object"}"#),
    ] {
        let fixture = Fixture::new(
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
