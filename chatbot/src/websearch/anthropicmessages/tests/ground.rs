use std::error::Error as _;
use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;

use super::super::Client;
use super::super::{
    ClientError, DEFAULT_MAX_USES, DEFAULT_TIMEOUT, EndpointError, Error, GROUNDING_SYSTEM,
    ResponseError, resolve_endpoint,
};
use super::{API_KEY, MODEL, QUERY, client, settings, stream_of};
use crate::ai::Citation;
use crate::ai::exchange::media;
use crate::ai::exchange::tests::support::{Captured, Reply, Stub, deadline, http, policy};
use crate::ai::{Failure, provider_status};
use crate::platform::analytics::Provider;
use crate::platform::errorchain::Chain;
use crate::websearch::Grounder;

const SUCCESS: &str = r#"{
  "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
  "stop_reason": "end_turn",
  "content": [
    {"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {"query": "서울 날씨"}},
    {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": [
      {"type": "web_search_result", "title": "기상청", "url": "https://www.weather.go.kr/", "encrypted_content": "x", "page_age": "1 hour ago"},
      {"type": "web_search_result", "title": "네이버 날씨", "url": "https://weather.naver.com/"}
    ]},
    {"type": "text", "text": "서울은 맑음 https://www.weather.go.kr/", "citations": []},
    {"type": "server_tool_use", "id": "srvtoolu_2", "name": "web_search", "input": {"query": "서울 기온"}},
    {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_2", "content": [
      {"type": "web_search_result", "title": "기온", "url": "https://example.com/temp"}
    ]},
    {"type": "text", "text": "기온은 28도 https://example.com/temp"}
  ],
  "usage": {"input_tokens": 9000, "output_tokens": 120, "server_tool_use": {"web_search_requests": 2}}
}"#;

async fn ground(stream: &str) -> Result<crate::websearch::Grounding, Error> {
    let stub = Stub::start(vec![Reply::events(stream)]).await;
    client(&stub.url).ground_until(QUERY, deadline()).await
}

async fn ground_success(max_uses: u64) -> (crate::websearch::Grounding, Captured) {
    let stub = Stub::start(vec![Reply::events(stream_of(SUCCESS))]).await;
    let base = format!("{}/anthropic/", stub.url);
    let mut configured = settings(&base);
    configured.max_uses = max_uses;
    let grounding = Client::new(configured, http(), policy(1, None))
        .expect("client")
        .ground_until(QUERY, deadline())
        .await
        .expect("ground");
    let [request] = stub.captured().try_into().expect("one request");
    (grounding, request)
}

#[tokio::test]
async fn ground_parses_search_response() {
    let (grounding, _) = ground_success(2).await;
    assert_eq!(
        grounding.brief,
        "서울은 맑음 https://www.weather.go.kr/\n기온은 28도 https://example.com/temp"
    );
    assert_eq!(grounding.search_requests, 2);
    assert!(grounding.searched());
    let urls: Vec<&str> = grounding
        .sources
        .iter()
        .map(|source| source.url.as_str())
        .collect();
    assert_eq!(
        urls,
        [
            "https://www.weather.go.kr/",
            "https://weather.naver.com/",
            "https://example.com/temp"
        ]
    );
    assert_eq!(grounding.sources[0].title, "기상청");
}

#[tokio::test]
async fn ground_sends_the_expected_request() {
    let (_, request) = ground_success(2).await;
    assert_eq!(
        (request.method.as_str(), request.target.as_str()),
        ("POST", "/anthropic/v1/messages")
    );
    for (name, value) in [
        ("x-api-key", API_KEY),
        ("anthropic-version", "2023-06-01"),
        ("content-type", "application/json"),
        ("accept", "text/event-stream"),
    ] {
        assert_eq!(request.header(name), Some(value), "{name}");
    }
    assert_eq!(
        request.json(),
        json!({
            "model": MODEL,
            "max_tokens": 2048,
            "thinking": {"type": "disabled"},
            "system": GROUNDING_SYSTEM,
            "messages": [{"role": "user", "content": QUERY}],
            "tools": [{"type": "web_search_20250305", "name": "web_search", "max_uses": 2}],
            "stream": true
        })
    );
    let body = String::from_utf8(request.body).expect("utf8 body");
    assert!(body.starts_with(r#"{"model":"claude-haiku-5-5","max_tokens":2048,"thinking":{"type":"disabled"},"system":"#), "{body}");
}

#[tokio::test]
async fn ground_without_search_reports_zero_requests() {
    let grounding = ground(&stream_of(r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"검색이 필요 없는 질문입니다."}],"usage":{"input_tokens":10,"output_tokens":5}}"#))
        .await
        .expect("ground");
    assert_eq!(grounding.search_requests, 0);
    assert!(!grounding.searched());
    assert_eq!(grounding.sources, Vec::<Citation>::new());
    assert_ne!(grounding.brief, "");
}

#[tokio::test]
async fn ground_counts_server_tool_use_when_requests_missing() {
    for usage in ["{}", r#"{"server_tool_use":{}}"#] {
        let message = format!(
            r#"{{"content":[
            {{"type":"server_tool_use","id":"a","name":"web_search","input":{{"query":"q"}}}},
            {{"type":"web_search_tool_result","tool_use_id":"a","content":[{{"type":"web_search_result","title":"t","url":"https://a.example/"}}]}},
            {{"type":"server_tool_use","id":"b","name":"web_search","input":{{"query":"q2"}}}},
            {{"type":"text","text":"근거"}}],"usage":{usage}}}"#
        );
        let grounding = ground(&stream_of(&message)).await.expect("ground");
        assert_eq!(grounding.search_requests, 2, "{usage}");
        assert!(grounding.searched(), "{usage}");
    }
}

#[tokio::test]
async fn ground_tool_error_without_text_fails() {
    let error = ground(&stream_of(r#"{"stop_reason":"end_turn","content":[
        {"type":"server_tool_use","id":"a","name":"web_search","input":{"query":"q"}},
        {"type":"web_search_tool_result","tool_use_id":"a","content":{"type":"web_search_tool_result_error","error_code":"max_uses_exceeded"}}],
        "usage":{"server_tool_use":{"web_search_requests":1}}}"#))
    .await
    .expect_err("tool failure");
    assert!(
        matches!(&error, Error::Response(ResponseError::SearchToolFailed(codes)) if codes == &["max_uses_exceeded"]),
        "{error:?}"
    );
    assert_eq!(
        Chain(&error).to_string(),
        "parse anthropic messages response: anthropic messages web_search tool failed: error_code max_uses_exceeded"
    );
}

#[tokio::test]
async fn ground_tool_error_with_text_still_returns_brief() {
    let grounding = ground(&stream_of(r#"{"content":[
        {"type":"web_search_tool_result","tool_use_id":"a","content":{"type":"web_search_tool_result_error","error_code":"unavailable"}},
        {"type":"text","text":"검색 실패로 답변 불가"}],"usage":{"server_tool_use":{"web_search_requests":1}}}"#))
    .await
    .expect("ground");
    assert_eq!(grounding.brief, "검색 실패로 답변 불가");
    assert_eq!(grounding.sources, Vec::<Citation>::new());
}

#[tokio::test]
async fn non_2xx_exposes_status_and_type_only() {
    let long_type = format!(
        r#"{{"error":{{"type":"{}","message":"leaked"}}}}"#,
        "a".repeat(1000)
    );
    for (status, body, want) in [
        (
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid key probe-key-value leaked"}}"#,
            "do anthropic messages request: anthropic messages status 401 type=authentication_error",
        ),
        (
            502,
            "gateway exploded",
            "do anthropic messages request: anthropic messages status 502",
        ),
        (
            429,
            long_type.as_str(),
            "do anthropic messages request: anthropic messages status 429",
        ),
    ] {
        let stub = Stub::start(vec![Reply::json(status, body)]).await;
        let error = client(&stub.url)
            .ground_until(QUERY, deadline())
            .await
            .expect_err("status");
        let message = Chain(&error).to_string();
        assert_eq!(message, want);
        assert_eq!(
            provider_status(&error).map(|status| status.status),
            Some(status)
        );
        assert!(
            !message.contains("leaked")
                && !message.contains("exploded")
                && !message.contains(API_KEY)
        );
    }
}

#[tokio::test]
async fn ground_rejects_oversized_event() {
    let body = format!("event: message_start\ndata: {}\n\n", "a".repeat(1 << 20));
    let error = ground(&body).await.expect_err("oversized");
    assert!(
        matches!(error, Error::Stream(super::super::StreamError::TooLarge)),
        "{error:?}"
    );
}

#[tokio::test]
async fn ground_honors_the_caller_deadline() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let mut configured = settings(&stub.url);
    configured.timeout = Duration::from_mins(1);
    let started = Instant::now();
    let error = Client::new(configured, http(), policy(1, None))
        .expect("client")
        .ground_until(QUERY, Instant::now() + Duration::from_millis(50))
        .await
        .expect_err("deadline");
    assert!(matches!(error, Error::Deadline(_)), "{error:?}");
    assert_eq!(
        Chain(&error).to_string(),
        "do anthropic messages request: deadline exceeded"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn ground_applies_the_configured_timeout() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let mut configured = settings(&stub.url);
    configured.timeout = Duration::from_millis(50);
    let client = Client::new(configured, http(), policy(1, None)).expect("client");
    let error = client.ground(QUERY, deadline()).await.expect_err("timeout");
    assert_eq!(error.search_requests, 0);
    assert_eq!(
        Chain(&error).to_string(),
        "ground web search: do anthropic messages request: deadline exceeded"
    );
}

#[tokio::test]
async fn ground_stops_at_the_callers_deadline() {
    let stub = Stub::start(vec![Reply::Hang]).await;
    let client = Client::new(settings(&stub.url), http(), policy(1, None)).expect("client");
    let started = Instant::now();
    let error = client
        .ground(QUERY, Instant::now() + Duration::from_millis(50))
        .await
        .expect_err("deadline");
    assert_eq!(
        Chain(&error).to_string(),
        "ground web search: do anthropic messages request: deadline exceeded"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn endpoint_resolution_accepts_valid_bases() {
    for (base_url, want) in [
        (
            "https://llm.example.com/anthropic",
            "https://llm.example.com/anthropic/v1/messages",
        ),
        (
            "https://llm.example.com/anthropic/",
            "https://llm.example.com/anthropic/v1/messages",
        ),
        (
            "https://api.example.com/v1",
            "https://api.example.com/v1/messages",
        ),
        (
            "https://api.example.com/v1/",
            "https://api.example.com/v1/messages",
        ),
        (
            " http://localhost:8080 ",
            "http://localhost:8080/v1/messages",
        ),
        (
            "https://api.example.com/v1/messages",
            "https://api.example.com/v1/messages",
        ),
    ] {
        let endpoint = resolve_endpoint(base_url).map(|(endpoint, _)| endpoint.to_string());
        assert_eq!(endpoint.as_deref(), Ok(want), "{base_url}");
    }
}

#[test]
fn endpoint_resolution_rejects_invalid_bases() {
    for (base_url, want) in [
        (
            "https://api.example.com/anthropic?x=1",
            EndpointError::QueryOrFragment,
        ),
        (
            "https://api.example.com/anthropic?",
            EndpointError::QueryOrFragment,
        ),
        (
            "https://api.example.com/anthropic#frag",
            EndpointError::QueryOrFragment,
        ),
        ("https://api.example.com/x#", EndpointError::QueryOrFragment),
        ("https://viewer@api.example.com", EndpointError::Credentials),
        ("ftp://api.example.com", EndpointError::NotAbsoluteHttp),
        ("api.example.com", EndpointError::NotAbsoluteHttp),
        ("http:opaque", EndpointError::NotAbsoluteHttp),
        ("", EndpointError::NotAbsoluteHttp),
    ] {
        let endpoint = resolve_endpoint(base_url).map(|(endpoint, _)| endpoint);
        assert_eq!(endpoint, Err(want), "{base_url}");
    }
    for base_url in [
        "http://[::1",
        "https://api.anthropic.com\\@evil.example",
        "https://api%2eanthropic.com",
        "https://ａｐｉ.anthropic.com",
        "https://0x7f000001",
        "https://api.example.com/a b",
    ] {
        assert!(
            matches!(resolve_endpoint(base_url), Err(EndpointError::Parse(_))),
            "{base_url}"
        );
    }
}

#[test]
fn endpoint_host_selects_the_analytics_provider() {
    for (base_url, want) in [
        ("https://api.anthropic.com", Provider::Anthropic),
        ("https://API.ANTHROPIC.COM", Provider::Anthropic),
        ("http://127.0.0.1:9", Provider::AnthropicCompatible),
    ] {
        let provider = resolve_endpoint(base_url).map(|(_, provider)| provider);
        assert_eq!(provider, Ok(want), "{base_url}");
    }
}

#[tokio::test]
async fn client_requires_key_and_model_and_applies_defaults() {
    let mut blank_key = settings("https://example.com");
    blank_key.api_key = " ";
    assert_eq!(
        Client::new(blank_key, http(), policy(1, None)).err(),
        Some(ClientError::EmptyApiKey)
    );
    let mut bad_key = settings("https://example.com");
    bad_key.api_key = "line\nbreak";
    assert_eq!(
        Client::new(bad_key, http(), policy(1, None)).err(),
        Some(ClientError::InvalidApiKey)
    );
    let mut blank_model = settings("https://example.com");
    blank_model.model = "";
    assert_eq!(
        Client::new(blank_model, http(), policy(1, None)).err(),
        Some(ClientError::EmptyModel)
    );
    let client = client("https://example.com");
    assert_eq!(
        (client.max_uses, client.timeout),
        (DEFAULT_MAX_USES, DEFAULT_TIMEOUT)
    );
    let error = client
        .ground_until("   ", deadline())
        .await
        .expect_err("empty query");
    assert_eq!(
        error.to_string(),
        "anthropic messages grounding query is empty"
    );
}

#[tokio::test]
async fn ground_rejects_non_stream_response() {
    let stub = Stub::start(vec![Reply::json(200, r#"{"content":[{"type":"text","text":"leaked"}],"usage":{"input_tokens":1,"output_tokens":1}}"#)]).await;
    let error = client(&stub.url)
        .ground_until(QUERY, deadline())
        .await
        .expect_err("not a stream");
    assert!(matches!(error, Error::NotEventStream));
    assert_eq!(
        error
            .source()
            .and_then(|source| source.downcast_ref::<Failure>()),
        Some(&Failure::MalformedProviderEnvelope)
    );
    assert!(!Chain(&error).to_string().contains("leaked"));
}

#[test]
fn event_stream_media_type_follows_mime_parsing() {
    for value in [
        "text/event-stream",
        "TEXT/Event-Stream",
        " text/event-stream ; charset=utf-8",
        "text/event-stream;",
        "text/event-stream; charset=\"utf-8\"",
        "text/event-stream; a=1; a=1",
        "text/event-stream; a=\"\"",
    ] {
        assert!(media::is_event_stream(value), "{value}");
    }
    for value in [
        "",
        "application/json",
        "text/event-stream; charset",
        "text/event-stream; a=1; a=2",
        "text/event-stream; =x",
        "text/event-stream; a=\"open",
        "text/event-stream-x",
        "text/event-stream; a=1;;",
    ] {
        assert!(!media::is_event_stream(value), "{value}");
    }
}
