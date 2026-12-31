use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::analytics::Outcome;
use chatbot_platform::errorchain::Chain;

use super::{OK_CHUNK, Setup, ask, events, token_reply, vertex, vertex_with_policy};
use crate::{CompleteError, CompleteFailure, CountError, ProviderError};
use chatbot_provider::ai::exchange::fixture::{Recorded, Reply, Stub, deadline, impatient};
use chatbot_provider::ai::{
    Generator, TransportError, WebSearch, is_deadline_exceeded, provider_status, provider_transport,
};

#[tokio::test]
async fn retryable_status_is_retried_after_retry_after() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![
        Reply::json(503, r#"{"error":{"code":503,"status":"UNAVAILABLE"}}"#)
            .header("Retry-After", "1"),
        events(&[OK_CHUNK]),
    ])
    .await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
    let started = std::time::Instant::now();
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, "ok");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(stub.captured().len(), 2);
    assert_eq!(token.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);
    let succeeded = recorded.observations().pop().expect("observation");
    assert_eq!(
        (succeeded.usage.output, succeeded.usage.reasoning_output),
        (3, 2)
    );
    assert_eq!(succeeded.billing.service_tier, "priority");
}

#[tokio::test]
async fn stalled_attempt_is_hedged_and_canceled() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::Hang, events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: Some(Duration::from_millis(200)),
    };
    let (client, recorded) = vertex(&setup, "");
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(result.text, "ok");
    assert_eq!(stub.captured().len(), 2);
    let mut outcomes = recorded.outcomes();
    outcomes.sort_by_key(Outcome::into_str);
    assert_eq!(outcomes, [Outcome::Canceled, Outcome::Succeeded]);
}

#[tokio::test]
async fn client_errors_are_not_retried() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![
        Reply::json(
            400,
            r#"{"error":{"code":400,"message":"bad","status":"INVALID_ARGUMENT"}}"#,
        ),
        events(&[OK_CHUNK]),
    ])
    .await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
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
        "consume vertex ai stream: stream vertex ai content: vertex ai provider request failed: vertex ai status 400 type=INVALID_ARGUMENT"
    );
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn a_stalled_error_body_still_reports_the_status() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::Stall {
        status: 400,
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body: br#"{"error":"#.to_vec(),
    }])
    .await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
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
async fn token_counting_is_not_hedged() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::stall("application/json")]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: Some(Duration::from_millis(50)),
    };
    let (client, recorded) = vertex(&setup, "");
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
async fn deadline_reports_context_deadline_exceeded() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::stall("text/event-stream")]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
    let error = client
        .complete(
            &ask("q"),
            tokio::time::Instant::now() + Duration::from_millis(300),
            None,
        )
        .await
        .expect_err("deadline");
    assert_matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Deadline(_))
    );
    assert!(is_deadline_exceeded(&error));
    assert_eq!(
        Chain(&error).to_string(),
        "consume vertex ai stream: stream vertex ai content: vertex ai provider request failed: deadline exceeded"
    );
    assert_eq!(error.result.model, super::MODEL);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

async fn timed_out_after_usage() -> (CompleteError, Arc<Recorded>) {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let usage = r#"{"candidates":[{"content":{"parts":[{"toolCall":{"toolType":"GOOGLE_SEARCH_WEB","args":{"queries":["a","b"]}}}]}}],"usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":7,"thoughtsTokenCount":13,"cachedContentTokenCount":3,"trafficType":"ON_DEMAND_PRIORITY"}}"#;
    let stub = Stub::start(vec![Reply::stall_after(super::framed(&[usage]))]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
    let mut request = ask("private prompt");
    request.model = Some("gemini-other".to_owned());
    request.web_search = WebSearch::Allowed;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let error = client
        .complete(&request, deadline, Some("context_memory"))
        .await
        .expect_err("deadline");
    (error, recorded)
}

#[tokio::test]
async fn timed_out_attempts_report_the_partial_result_in_the_error() {
    let (error, _) = timed_out_after_usage().await;
    assert_matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Deadline(_))
    );
    assert_eq!(
        (
            error.result.usage.input,
            error.result.usage.output,
            error.result.usage.reasoning_output,
            error.result.usage.cached_input,
            error.result.web_search_calls,
            error.result.additional_cost_unknown
        ),
        (11, 7, 13, 3, 2, true)
    );
    assert_eq!(error.result.billing.service_tier, "priority");
}

#[tokio::test]
async fn timed_out_attempts_keep_partial_usage_and_the_requested_model() {
    let (_, recorded) = timed_out_after_usage().await;
    let observation = recorded.observations().pop().expect("observation");
    assert_eq!(observation.outcome, Some(Outcome::Failed));
    assert_eq!(
        (observation.model.as_str(), observation.operation.as_str()),
        ("gemini-other", "context_memory")
    );
    let usage = observation.usage;
    assert!(usage.reported);
    assert_eq!(
        (
            usage.input,
            usage.output,
            usage.reasoning_output,
            usage.cached_input
        ),
        (11, 20, 13, 3)
    );
    assert_eq!(observation.billing.service_tier, "priority");
    assert_eq!(
        (
            observation.search_requests,
            observation.additional_cost_unknown
        ),
        (2, true)
    );
}

#[tokio::test]
async fn missing_headers_stop_after_one_unconfirmed_submission() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::Hang]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 2,
        hedge: None,
    };
    let (client, recorded) = vertex_with_policy(&setup, "", impatient(2));
    let error = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("header timeout");
    assert!(
        provider_transport(&error).is_some_and(TransportError::is_timeout),
        "{error:?}"
    );
    assert_eq!(
        Chain(&error).to_string(),
        "consume vertex ai stream: stream vertex ai content: vertex ai provider request failed: vertex ai transport failed"
    );
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(token.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn token_counting_times_out_without_headers() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::Hang]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, _) = vertex_with_policy(&setup, "", impatient(1));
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
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::json(503, "{}"), events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 3,
        hedge: Some(Duration::from_millis(200)),
    };
    let (client, recorded) = vertex(&setup, "");
    let mut request = ask("q");
    request.disable_retries = true;
    client
        .complete(&request, deadline(), None)
        .await
        .expect_err("unavailable");
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn generator_returns_the_completion_under_the_operation_label() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, recorded) = vertex(&setup, "");
    let generator: &dyn Generator = &client;
    let result = generator
        .generate(&ask("q"), deadline(), Some("context_memory"))
        .await
        .expect("generate");
    assert_eq!(result.text, "ok");
    let operations: Vec<_> = recorded
        .observations()
        .into_iter()
        .map(|observation| observation.operation)
        .collect();
    assert_eq!(operations, ["context_memory"]);
}

#[tokio::test]
async fn hedged_deadline_preserves_partial_usage_over_empty_hedge() {
    let partial =
        "data: {\"usageMetadata\":{\"promptTokenCount\":21,\"candidatesTokenCount\":4}}\n\n";
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![Reply::stall_after(partial), Reply::Hang]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 2,
        hedge: Some(Duration::from_millis(50)),
    };
    let (client, _) = vertex(&setup, "");
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    let error = client
        .complete(&ask("q"), deadline, None)
        .await
        .expect_err("deadline");
    assert_matches!(
        error.failure,
        CompleteFailure::Stream(ProviderError::Deadline(_))
    );
    assert_eq!(error.result.usage.input, 21);
    assert_eq!(error.result.usage.output, 4);
}
