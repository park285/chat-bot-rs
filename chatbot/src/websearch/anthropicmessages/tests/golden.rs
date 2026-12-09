use std::sync::Arc;

use super::super::{Client, Error, ResponseError};
use super::{QUERY, settings};
use crate::ai::exchange::SharedRecorder;
use crate::ai::exchange::tests::support::{Recorded, Reply, Stub, deadline, http, policy};
use crate::ai::{Failure, provider_status};
use crate::platform::errorchain::Chain;

fn reply(status: u16, content_type: &str, body: &str) -> Reply {
    Reply::Respond {
        status,
        headers: vec![("Content-Type".to_owned(), content_type.to_owned())],
        body: body.as_bytes().to_vec(),
    }
}

#[tokio::test]
async fn anthropic_websearch_grounding_succeeds_and_records_usage() {
    let stream = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"probe-model\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"server_tool_use\":{\"web_search_requests\":1}}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[{\"type\":\"web_search_result\",\"title\":\"Example\",\"url\":\"https://example.com/news\"}]}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"Summary text\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let stub = Stub::start(vec![reply(200, "text/event-stream", stream)]).await;
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let client = Client::new(settings(&stub.url), http(), policy(1, None))
        .expect("client")
        .with_recorder(sink);
    let grounding = client
        .ground_until(QUERY, deadline())
        .await
        .expect("grounding");
    assert_eq!(grounding.brief, "Summary text");
    assert_eq!(grounding.search_requests, 1);
    assert_eq!(grounding.sources.len(), 1);
    assert_eq!(grounding.sources[0].url, "https://example.com/news");
    let obs = &recorded.observations()[0];
    assert_eq!(obs.usage.input, 10);
    assert_eq!(obs.search_requests, 1);
}

#[tokio::test]
async fn anthropic_websearch_grounding_rejects_malformed_stream_and_http_error() {
    let bad_stub = Stub::start(vec![reply(
        200,
        "text/event-stream",
        "event: message_start\ndata: {broken\n\n",
    )])
    .await;
    let bad_client = Client::new(settings(&bad_stub.url), http(), policy(1, None)).expect("client");
    let error = bad_client
        .ground_until(QUERY, deadline())
        .await
        .expect_err("malformed stream");
    let message = Chain(&error).to_string();
    assert!(!message.contains("provider provider"), "{message}");
    assert!(
        std::iter::successors(Some(&error as &(dyn std::error::Error + 'static)), |e| e
            .source())
        .any(|e| matches!(
            e.downcast_ref::<Failure>(),
            Some(Failure::MalformedProviderEnvelope)
        ))
    );

    let err_stub = Stub::start(vec![reply(
        503,
        "application/json",
        "{\"error\":{\"message\":\"busy\"}}",
    )])
    .await;
    let err_client = Client::new(settings(&err_stub.url), http(), policy(1, None)).expect("client");
    let error = err_client
        .ground_until(QUERY, deadline())
        .await
        .expect_err("503");
    assert_eq!(provider_status(&error).map(|s| s.status), Some(503));
}

#[tokio::test]
async fn anthropic_websearch_grounding_reports_search_tool_error() {
    let tool_fail = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"probe-model\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":{\"type\":\"web_search_tool_result_error\",\"error_code\":\"too_many_requests\"}}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let fail_stub = Stub::start(vec![reply(200, "text/event-stream", tool_fail)]).await;
    let fail_client =
        Client::new(settings(&fail_stub.url), http(), policy(1, None)).expect("client");
    let error = fail_client
        .ground_until(QUERY, deadline())
        .await
        .expect_err("tool failed");
    assert!(matches!(
        error,
        Error::Response(ResponseError::SearchToolFailed(_))
    ));
}
