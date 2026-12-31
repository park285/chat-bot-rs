use chatbot_platform::errorchain::Chain;
use std::assert_matches;

use super::{Setup, ask, gemini, token_reply, vertex};
use crate::{CompleteFailure, Invalid};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline};
use chatbot_provider::ai::provider_status;

#[tokio::test]
async fn vertex_preserves_http_status_on_missing_or_out_of_range_error_codes() {
    for (status, body) in [
        (502_u16, r#"{"error":{"message":"upstream"}}"#),
        (503_u16, r#"{"error":{"code":-5,"message":"bad code"}}"#),
    ] {
        let stub = Stub::start(vec![Reply::Respond {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.as_bytes().to_vec(),
        }])
        .await;
        let (client, _) = gemini(&stub.url);
        let error = client
            .complete(&ask("hi"), deadline(), None)
            .await
            .expect_err("http error");
        assert_eq!(provider_status(&error).map(|s| s.status), Some(status));
    }
}

#[tokio::test]
async fn vertex_skips_null_candidates_and_splits_events_at_earliest_blank_line() {
    let raw_stream = concat!(
        "data: {\"candidates\":[null]}\r\n\r\n",
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"hello\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":1,\"totalTokenCount\":4},\"modelVersion\":\"served\"}\n\n"
    );
    let stub = Stub::start(vec![
        token_reply(3600),
        Reply::Respond {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/event-stream".to_owned())],
            body: raw_stream.as_bytes().to_vec(),
        },
    ])
    .await;
    let setup = Setup {
        base: &stub.url,
        token_url: &stub.url,
        attempts: 1,
        hedge: None,
    };
    let (client, _) = vertex(&setup, "standard");
    let result = client
        .complete(&ask("hi"), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, "hello");

    let safety = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"\"}]},\"finishReason\":\"SAFETY\"}]}\n\n";
    let stub = Stub::start(vec![Reply::Respond {
        status: 200,
        headers: vec![("Content-Type".to_owned(), "text/event-stream".to_owned())],
        body: safety.as_bytes().to_vec(),
    }])
    .await;
    let (client, _) = gemini(&stub.url);
    let error = client
        .complete(&ask("hi"), deadline(), None)
        .await
        .expect_err("safety finish");
    assert_matches!(
        error.failure,
        CompleteFailure::Validate(Invalid::FinishReason(ref r)) if r == "SAFETY",
    );
    assert!(Chain(&error).to_string().contains("\"SAFETY\""));
}

#[tokio::test]
async fn final_event_without_separator_appends_each_visible_part_once() {
    let stream = concat!(
        r#"data: {"candidates":[{"content":{"parts":[{"text":"first "}]}}]}"#,
        "\r\n\r\n",
        r#"data: {"candidates":[{"content":{"parts":[null,{"text":"눈"},{"thought":true,"text":"hidden"},{"text":"꽃"}]},"finishReason":"STOP"}]}"#,
    );
    let stub = Stub::start(vec![Reply::events(stream.to_owned())]).await;
    let (client, _) = gemini(&stub.url);
    let result = client
        .complete(&ask("hi"), deadline(), None)
        .await
        .expect("final event");
    assert_eq!(result.text, "first 눈꽃");
}
