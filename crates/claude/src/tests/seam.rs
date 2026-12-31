use std::assert_matches;
use std::time::Duration;

use chatbot_observability::analytics::Outcome;
use chatbot_platform::errorchain::Chain;
use serde_json::json;

use super::{MODEL, SEARCHED, ask, event, message_sse, recorded, structured_request, with_policy};
use crate::{CountError, ProviderError};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline, impatient};
use chatbot_provider::ai::{
    Failure, Generator, TransportError, Video, is_deadline_exceeded, provider_failure,
    provider_status, provider_transport,
};

#[tokio::test]
async fn retryable_status_is_retried_after_retry_after() {
    let stub = Stub::start(vec![
        Reply::json(503, r#"{"error":{"type":"overloaded_error"}}"#).header("Retry-After", "1"),
        Reply::events(message_sse(SEARCHED)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let started = std::time::Instant::now();
    let result = client
        .complete(&structured_request(), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, r#"{"answer":"ok"}"#);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(stub.captured().len(), 2);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);
}

#[tokio::test]
async fn stalled_attempt_is_hedged_and_canceled() {
    let stub = Stub::start(vec![Reply::Hang, Reply::events(message_sse(SEARCHED))]).await;
    let (client, recorded) = recorded(&stub.url, 3, Some(Duration::from_millis(200)));
    let result = client
        .complete(&structured_request(), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, r#"{"answer":"ok"}"#);
    assert_eq!(stub.captured().len(), 2);
    let mut outcomes = recorded.outcomes();
    outcomes.sort_by_key(Outcome::into_str);
    assert_eq!(outcomes, [Outcome::Canceled, Outcome::Succeeded]);
    let succeeded = recorded
        .observations()
        .into_iter()
        .find(|observation| observation.outcome == Some(Outcome::Succeeded))
        .expect("succeeded observation");
    assert_eq!(succeeded.usage.input, 150);
    assert_eq!(succeeded.search_requests, 1);
}

#[tokio::test]
async fn client_errors_are_not_retried() {
    let stub = Stub::start(vec![
        Reply::json(400, r#"{"error":{"type":"invalid_request_error"}}"#)
            .header("request-id", "req_1"),
        Reply::events(message_sse(SEARCHED)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("bad request");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(400)
    );
    assert_eq!(
        Chain(&error).to_string(),
        "stream claude message: claude provider request failed: claude status 400 type=invalid_request_error request_id=req_1"
    );
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

fn stalled_error(status: u16) -> Reply {
    Reply::Stall {
        status,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body: br#"{"error":"#.to_vec(),
    }
}

#[tokio::test]
async fn a_stalled_error_body_still_reports_the_status() {
    let stub = Stub::start(vec![stalled_error(400)]).await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let error = client
        .complete(
            &ask("q"),
            tokio::time::Instant::now() + Duration::from_secs(8),
            None,
        )
        .await
        .expect_err("bad request");
    let status = provider_status(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert_eq!((status.status, status.error_type.as_deref()), (400, None));
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn a_stalled_retryable_error_body_is_retried() {
    let stub = Stub::start(vec![
        stalled_error(503),
        Reply::events(message_sse(SEARCHED)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, None);
    let result = client
        .complete(
            &structured_request(),
            tokio::time::Instant::now() + Duration::from_secs(8),
            None,
        )
        .await
        .expect("complete");
    assert_eq!(result.text, r#"{"answer":"ok"}"#);
    assert_eq!(stub.captured().len(), 2);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);
}

#[tokio::test]
async fn token_counting_is_not_hedged() {
    let stub = Stub::start(vec![
        Reply::stall("application/json"),
        Reply::json(200, r#"{"input_tokens": 7}"#),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, Some(Duration::from_millis(50)));
    let error = client
        .count_input_tokens(
            &ask("q"),
            tokio::time::Instant::now() + Duration::from_millis(400),
        )
        .await
        .expect_err("deadline");
    assert_matches!(
        error,
        CountError::Provider(ProviderError::Deadline(_)),
        "{error:?}"
    );
    assert_eq!(stub.captured().len(), 1);
    assert!(recorded.observations().is_empty());
}

#[tokio::test]
async fn timed_out_attempts_keep_the_usage_streamed_so_far() {
    let started = event(
        &json!({"type": "message_start", "message": {"id": "msg_1", "type": "message",
        "role": "assistant", "model": MODEL, "content": [],
        "usage": {"input_tokens": 11, "output_tokens": 1, "cache_read_input_tokens": 3}}}),
    );
    let stub = Stub::start(vec![Reply::stall_after(started)]).await;
    let (client, recorded) = recorded(&stub.url, 1, None);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let error = client
        .complete(&ask("q"), deadline, None)
        .await
        .expect_err("deadline");
    assert!(is_deadline_exceeded(&error));
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(observation.outcome, Some(Outcome::Failed));
    let usage = observation.usage;
    assert_eq!(
        (
            usage.reported,
            usage.input,
            usage.output,
            usage.cached_input
        ),
        (true, 14, 1, 3)
    );
}

#[tokio::test]
async fn missing_headers_stop_after_one_unconfirmed_submission() {
    let stub = Stub::start(vec![Reply::Hang, Reply::events(message_sse(SEARCHED))]).await;
    let (client, recorded) = with_policy(&stub.url, impatient(2));
    let error = client
        .complete(&structured_request(), deadline(), None)
        .await
        .expect_err("header timeout");
    assert!(provider_transport(&error).is_some_and(TransportError::is_timeout));
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn exhausted_header_timeouts_are_timed_out_transport_errors() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let (client, _) = with_policy(&stub.url, impatient(1));
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("header timeout");
    assert!(
        provider_transport(&error).is_some_and(TransportError::is_timeout),
        "{error:?}"
    );
    assert_eq!(error.result.model, MODEL);
    let error = client
        .count_input_tokens(&ask("q"), deadline())
        .await
        .expect_err("header timeout");
    assert_matches!(
        &error,
        CountError::Provider(ProviderError::Transport(transport)) if transport.is_timeout(),
        "{error:?}",
    );
}

#[tokio::test]
async fn requests_that_disable_retries_get_one_attempt() {
    let stub = Stub::start(vec![
        Reply::json(503, "{}"),
        Reply::events(message_sse(SEARCHED)),
    ])
    .await;
    let (client, recorded) = recorded(&stub.url, 3, Some(Duration::from_millis(200)));
    let mut request = structured_request();
    request.disable_retries = true;
    client
        .complete(&request, deadline(), None)
        .await
        .expect_err("unavailable");
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn non_string_error_types_are_dropped() {
    let stub = Stub::start(vec![Reply::json(400, r#"{"error":{"type":5}}"#)]).await;
    let (client, _) = recorded(&stub.url, 1, None);
    let error = client
        .complete(&structured_request(), deadline(), None)
        .await
        .expect_err("bad request");
    let status = provider_status(&error).expect("status");
    assert_eq!((status.status, status.error_type.as_deref()), (400, None));
}

#[tokio::test]
async fn generator_counts_input_tokens_but_estimates_no_videos() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"input_tokens": 7}"#)]).await;
    let (client, _) = recorded(&stub.url, 1, None);
    let generator: &dyn Generator = &client;
    assert!(generator.video_estimator().is_none());
    let counted = generator
        .input_token_counter()
        .expect("counter")
        .count_input_tokens(&ask("q"), deadline())
        .await
        .expect("count");
    assert_eq!(counted, 7);
    let mut video = ask("q");
    video.videos = vec![Video::new("https://youtu.be/J-uSa6gguww")];
    let error = generator
        .generate(&video, deadline(), None)
        .await
        .expect_err("video");
    assert_eq!(
        provider_failure(&error),
        Some(Failure::VideoInputUnsupported)
    );
}

#[tokio::test]
async fn generator_keeps_the_provider_status_and_the_operation_label() {
    let stub = Stub::start(vec![Reply::json(
        400,
        r#"{"error":{"type":"invalid_request_error"}}"#,
    )])
    .await;
    let (client, recorded) = recorded(&stub.url, 1, None);
    let generator: &dyn Generator = &client;
    let error = generator
        .generate(&structured_request(), deadline(), Some("context_memory"))
        .await
        .expect_err("bad request");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(400)
    );
    let operations: Vec<_> = recorded
        .observations()
        .into_iter()
        .map(|observation| observation.operation)
        .collect();
    assert_eq!(operations, ["context_memory"]);
}

#[tokio::test]
async fn hedged_deadline_preserves_partial_usage_over_empty_hedge() {
    let started = event(
        &json!({"type": "message_start", "message": {"id": "msg_1", "type": "message",
        "role": "assistant", "model": MODEL, "content": [],
        "usage": {"input_tokens": 17, "output_tokens": 2, "cache_read_input_tokens": 5}}}),
    );
    let stub = Stub::start(vec![Reply::stall_after(started), Reply::Hang]).await;
    let (client, _) = recorded(&stub.url, 2, Some(Duration::from_millis(50)));
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    let error = client
        .complete(&ask("q"), deadline, None)
        .await
        .expect_err("deadline");
    assert!(is_deadline_exceeded(&error));
    assert_eq!(error.result.usage.input, 22);
    assert_eq!(error.result.usage.output, 2);
}
