use std::num::NonZeroU32;
use std::time::Duration;

use super::super::{Client, Error};
use serde_json::json;

use chatbot_observability::analytics::Outcome;
use chatbot_platform::errorchain::Chain;

use super::{QUERY, event, recorded, settings, stream_of};
use crate::ai::attempt::Policy;
use crate::ai::exchange::fixture::{Reply, Stub, deadline, http};
use crate::ai::{is_deadline_exceeded, provider_status, provider_transport};

const ANSWER: &str = r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"근거"}],"usage":{"input_tokens":3,"output_tokens":2}}"#;

#[tokio::test]
async fn retryable_status_is_retried_after_retry_after() {
    let stub = Stub::start(vec![
        Reply::json(503, r#"{"error":{"type":"overloaded_error"}}"#).header("Retry-After", "1"),
        Reply::events(stream_of(ANSWER)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let started = std::time::Instant::now();
    let grounding = client
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    assert_eq!(grounding.brief, "근거");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(stub.captured().len(), 2);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);
}

#[tokio::test]
async fn waiting_for_headers_is_hedged_and_canceled() {
    let stub = Stub::start(vec![Reply::Hang, Reply::events(stream_of(ANSWER))]).await;
    let (client, recorded) = recorded(&stub.url, 3, Some(Duration::from_millis(200)));
    let grounding = client
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    assert_eq!(grounding.brief, "근거");
    assert_eq!(stub.captured().len(), 2);
    let mut outcomes = recorded.outcomes();
    outcomes.sort_by_key(|outcome| outcome.as_str());
    assert_eq!(outcomes, [Outcome::Canceled, Outcome::Succeeded]);
    let canceled = recorded
        .observations()
        .into_iter()
        .find(|observation| observation.outcome == Some(Outcome::Canceled))
        .expect("canceled observation");
    assert!(canceled.additional_cost_unknown);
}

#[tokio::test]
async fn a_stalled_body_after_headers_does_not_launch_a_second_search() {
    let stub = Stub::start(vec![
        Reply::stall("text/event-stream"),
        Reply::events(stream_of(ANSWER)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, Some(Duration::from_millis(250)));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let error = client
        .ground_until(QUERY, deadline)
        .await
        .expect_err("body stalled");
    assert!(is_deadline_exceeded(&error));
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn client_errors_are_not_retried() {
    let stub = Stub::start(vec![
        Reply::json(400, r#"{"error":{"type":"invalid_request_error"}}"#),
        Reply::events(stream_of(ANSWER)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let error = client
        .ground_until(QUERY, deadline())
        .await
        .expect_err("bad request");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(400)
    );
    assert_eq!(
        Chain(&error).to_string(),
        "do anthropic messages request: anthropic messages status 400 type=invalid_request_error"
    );
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn a_stalled_error_body_still_reports_the_status() {
    let stub = Stub::start(vec![Reply::Stall {
        status: 400,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body: br#"{"error":"#.to_vec(),
    }])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let error = client
        .ground_until(QUERY, tokio::time::Instant::now() + Duration::from_secs(8))
        .await
        .expect_err("bad request");
    let status = provider_status(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert_eq!((status.status, status.error_type.as_deref()), (400, None));
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn header_timeout_maps_to_a_timed_out_transport_error() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let policy = Policy {
        max_attempts: NonZeroU32::MIN,
        header_timeout: Duration::from_millis(100),
        hedge_after: None,
        observer: None,
    };
    let error = Client::new(settings(&stub.url), http(), policy)
        .expect("client")
        .ground_until(QUERY, deadline())
        .await
        .expect_err("header timeout");
    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    assert!(provider_transport(&error).is_some_and(crate::ai::TransportError::is_timeout));
    assert_eq!(
        Chain(&error).to_string(),
        "do anthropic messages request: anthropic messages transport failed"
    );
}

#[tokio::test]
async fn timed_out_attempts_keep_the_final_usage() {
    let partial: String = [
        json!({"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant",
            "model": "m", "content": [], "usage": {"input_tokens": 3, "output_tokens": 1}}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
            "usage": {"input_tokens": 3, "output_tokens": 5, "server_tool_use": {"web_search_requests": 2}}}),
    ]
    .iter()
    .map(event)
    .collect();
    let stub = Stub::start(vec![Reply::stall_after(partial)]).await;
    let (client, recorded) = recorded(&stub.url, 1, None);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let error = client
        .ground_until(QUERY, deadline)
        .await
        .expect_err("deadline");
    assert!(is_deadline_exceeded(&error));
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(observation.outcome, Some(Outcome::Failed));
    assert_eq!(observation.search_requests, 2);
    let usage = observation.usage;
    assert_eq!((usage.reported, usage.input, usage.output), (true, 3, 5));
}
