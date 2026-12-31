use chatbot_platform::errorchain::Chain;
use std::assert_matches;

use super::{API_KEY, WORKSPACE, ask, client, message_sse};
use crate::{CompleteFailure, Invalid};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline};
use chatbot_provider::ai::provider_status;

#[tokio::test]
async fn claude_handles_refusal_stop_reason_and_status_errors() {
    let refusal = r#"{"id":"m","type":"message","role":"assistant","model":"served","content":[],"stop_reason":"refusal","stop_details":{"category":"cyber"},"usage":{"input_tokens":5,"output_tokens":0}}"#;
    let stub = Stub::start(vec![Reply::events(message_sse(refusal))]).await;
    let error = client(&stub.url)
        .complete(&ask("test"), deadline(), None)
        .await
        .expect_err("refusal");
    assert_matches!(
        error.failure,
        CompleteFailure::Validate(Invalid::Refused(ref cat)) if cat == "cyber",
    );
    assert!(Chain(&error).to_string().contains("\"cyber\""));

    let max_tokens = r#"{"id":"m","type":"message","role":"assistant","model":"served","content":[{"type":"text","text":"cut"}],"stop_reason":"max_tokens","usage":{"input_tokens":5,"output_tokens":10}}"#;
    let stub = Stub::start(vec![Reply::events(message_sse(max_tokens))]).await;
    let error = client(&stub.url)
        .complete(&ask("test"), deadline(), None)
        .await
        .expect_err("max_tokens");
    assert_matches!(
        error.failure,
        CompleteFailure::Validate(Invalid::StopReason(ref reason)) if reason == "max_tokens",
    );

    let err_stub = Stub::start(vec![Reply::Respond {
        status: 529,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body: br#"{"error":{"type":"overloaded_error","message":"busy"}}"#.to_vec(),
    }])
    .await;
    let error = client(&err_stub.url)
        .complete(&ask("test"), deadline(), None)
        .await
        .expect_err("529");
    assert_eq!(provider_status(&error).map(|s| s.status), Some(529));
    let req = err_stub.captured().remove(0);
    assert_eq!(
        req.header("authorization"),
        Some(format!("Bearer {API_KEY}").as_str())
    );
    assert_eq!(req.header("anthropic-workspace-id"), Some(WORKSPACE));
}
