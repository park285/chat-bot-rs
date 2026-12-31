use std::assert_matches;
use std::time::Duration;

use chatbot_observability::analytics::Outcome;
use chatbot_platform::errorchain::Chain;

use crate::fixture::{
    API_KEY, Fixture, Reply, events, json, policy, response, stream, stream_headers,
};
use crate::{Error, InvalidRequest, Malformed};
use chatbot_provider::ai::llm::OutputError;
use chatbot_provider::ai::{
    CompletionRequest, Failure, ImageGenerationRequest, InputImage, Message, Role, WebSearch,
    provider_failure, provider_status,
};
use chatbot_provider::ai::{CompletionResult, Generator};
use chatbot_provider::config::Breaker;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimage";
const PNG_B64: &str = "iVBORw0KGgppbWFnZQ==";

fn request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, "hello")],
        ..CompletionRequest::default()
    }
}

const fn breaker() -> Breaker {
    Breaker {
        interval: Duration::from_secs(60),
        open_timeout: Duration::from_secs(60),
        failure_count: 1,
        half_open_max_requests: 1,
    }
}

fn completed(output: &str) -> Vec<u8> {
    let completed = format!(
        r#"{{"type":"response.completed","response":{{"model":"gpt-5.4-mini","status":"completed","usage":{{"input_tokens":4,"output_tokens":2,"total_tokens":6}},"output":{output}}}}}"#
    );
    stream(&events(&[("response.completed", &completed)]))
}

fn answer() -> Vec<u8> {
    completed(
        r#"[{"type":"message","status":"completed","content":[{"type":"output_text","text":"fine"}]}]"#,
    )
}

fn deadline() -> tokio::time::Instant {
    crate::fixture::deadline()
}

#[tokio::test]
async fn open_breaker_records_failure_without_retry() {
    let fixture = Fixture::with_breaker(
        policy(3, None),
        Some(breaker()),
        vec![Reply::Full(json(500, "{}")), Reply::Full(answer())],
    )
    .await;
    let error = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("breaker open");
    assert_matches!(error, Error::BreakerOpenAfterAttempt, "{error:?}");
    assert_eq!(fixture.server.requests().len(), 1);
    assert_eq!(
        fixture.observed.outcomes(),
        [Outcome::Failed, Outcome::Failed]
    );
}

#[tokio::test]
async fn hedge_loser_does_not_count_against_breaker() {
    let fixture = Fixture::with_breaker(
        policy(2, Some(Duration::from_millis(80))),
        Some(breaker()),
        vec![
            Reply::Stall(Vec::new()),
            Reply::Full(answer()),
            Reply::Full(answer()),
        ],
    )
    .await;
    let first = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect("hedged");
    assert_eq!(first.text, "fine");
    let second = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect("breaker closed");
    assert_eq!(second.text, "fine");
}

#[tokio::test]
async fn refusals_are_excluded_from_breaker() {
    let refusal = || {
        Reply::Full(completed(
            r#"[{"type":"message","status":"completed","content":[{"type":"refusal","refusal":"no"}]}]"#,
        ))
    };
    let fixture =
        Fixture::with_breaker(policy(1, None), Some(breaker()), vec![refusal(), refusal()]).await;
    for _ in 0..2 {
        let error = fixture
            .client
            .complete(&request(), deadline())
            .await
            .expect_err("refusal");
        assert_matches!(error, Error::Output(OutputError::Refusal));
    }
    assert_eq!(fixture.server.requests().len(), 2);
}

#[tokio::test]
async fn required_search_must_be_observed() {
    let fixture = Fixture::with_breaker(
        policy(1, None),
        Some(breaker()),
        vec![Reply::Full(answer()), Reply::Full(answer())],
    )
    .await;
    let grounded = CompletionRequest {
        web_search: WebSearch::Required,
        ..request()
    };
    for _ in 0..2 {
        let error = fixture
            .client
            .complete(&grounded, deadline())
            .await
            .expect_err("no search");
        assert_matches!(error, Error::WebSearchNotObserved);
    }
    let observations = fixture.observed.taken();
    assert_eq!(observations.len(), 2);
    assert!(
        observations
            .iter()
            .all(|observation| observation.operation == "grounding"
                && observation.outcome == Some(Outcome::Failed))
    );
}

#[tokio::test]
async fn labeled_completion_overrides_operation() {
    let fixture = Fixture::new(policy(1, None), vec![Reply::Full(answer())]).await;
    fixture
        .client
        .complete_metered(Some("context_memory"), &request(), deadline())
        .await
        .0
        .expect("completion");
    assert_eq!(fixture.observed.taken()[0].operation, "context_memory");
}

#[tokio::test]
async fn request_headers_follow_route() {
    let fixture = Fixture::new(
        policy(1, None),
        vec![
            Reply::Full(answer()),
            Reply::Full(json(
                200,
                r#"{"object":"response.input_tokens","input_tokens":7}"#,
            )),
        ],
    )
    .await;
    fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect("completion");
    assert_eq!(
        fixture
            .client
            .count_input_tokens(&request(), deadline())
            .await
            .expect("count"),
        7
    );
    let captured = fixture.server.requests();
    assert_eq!(captured[0].request_line(), "POST /v1/responses HTTP/1.1");
    assert_eq!(
        captured[0].header("authorization"),
        Some(format!("Bearer {API_KEY}").as_str())
    );
    assert_eq!(captured[0].header("accept"), Some("application/json"));
    assert_eq!(captured[0].header("content-type"), Some("application/json"));
    assert_eq!(captured[0].json()["stream"], true);
    assert_eq!(
        captured[1].request_line(),
        "POST /v1/responses/input_tokens HTTP/1.1"
    );
    assert_eq!(captured[1].header("accept"), Some("*/*"));
}

#[tokio::test]
async fn input_token_rejections_map_to_unavailable() {
    let fixture = Fixture::new(policy(3, None), vec![Reply::Full(json(404, "{}"))]).await;
    let error = fixture
        .client
        .count_input_tokens(&request(), deadline())
        .await
        .expect_err("unsupported");
    assert_matches!(error, Error::InputTokenCountUnavailable(_));
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(404)
    );
    assert_eq!(
        provider_failure(&error),
        Some(Failure::InputTokenCountUnsupported)
    );
    assert!(fixture.observed.taken().is_empty());
}

#[tokio::test]
async fn input_token_body_is_bounded_at_four_kibibytes() {
    let body = |size: usize| {
        let count = r#"{"object":"response.input_tokens","input_tokens":7}"#;
        let padded = format!("{count}{}", " ".repeat(size - count.len()));
        Reply::Full(json(200, &padded))
    };
    let fixture = Fixture::new(policy(1, None), vec![body(4096), body(4097)]).await;
    let at_limit = fixture
        .client
        .count_input_tokens(&request(), deadline())
        .await
        .expect("at limit");
    let over = fixture
        .client
        .count_input_tokens(&request(), deadline())
        .await
        .expect_err("over limit");
    assert_eq!(at_limit, 7);
    assert_matches!(over, Error::OutputTooLarge);
}

fn edit_request() -> ImageGenerationRequest {
    ImageGenerationRequest {
        prompt: " redraw ".to_owned(),
        model: Some("gpt-image-2".to_owned()),
        input_images: vec![InputImage {
            data: PNG.to_vec().into(),
            mime_type: "image/png".to_owned(),
        }],
        ..ImageGenerationRequest::default()
    }
}

#[tokio::test]
async fn image_edit_streams_multipart_and_reports_image_billing() {
    let completed = format!(
        r#"{{"type":"image_edit.completed","b64_json":"{PNG_B64}","usage":{{"input_tokens":5,"output_tokens":9,"total_tokens":14,"input_tokens_details":{{"text_tokens":3,"image_tokens":2}}}}}}"#
    );
    let fixture = Fixture::new(
        policy(1, None),
        vec![Reply::Full(stream(&events(&[(
            "image_edit.completed",
            &completed,
        )])))],
    )
    .await;
    let result = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect("edit");
    assert_eq!(result.image_data, PNG);
    assert_eq!(result.mime_type, "image/png");
    let captured = fixture.server.requests();
    assert_eq!(captured[0].request_line(), "POST /v1/images/edits HTTP/1.1");
    let body = String::from_utf8_lossy(&captured[0].body).into_owned();
    for field in [
        "name=\"model\"\r\n\r\ngpt-image-2\r\n",
        "name=\"prompt\"\r\n\r\nredraw\r\n",
        "name=\"stream\"\r\n\r\ntrue\r\n",
        "filename=\"input.png\"\r\nContent-Type: image/png\r\n",
    ] {
        assert!(body.contains(field), "{field}");
    }
    let observation = &fixture.observed.taken()[0];
    assert_eq!(observation.operation, "image_edit");
    assert!(!observation.additional_cost_unknown);
    assert_eq!(
        observation
            .billing
            .image
            .map(|image| (image.text_input, image.image_input)),
        Some((3, 2))
    );
}

#[tokio::test]
async fn image_edit_rejections() {
    let blocked = json(
        400,
        r#"{"error":{"code":"moderation_blocked","type":"image_generation_user_error"}}"#,
    );
    let wrong_type = response(200, &[("Content-Type", "application/json")], b"{}");
    let fixture = Fixture::new(
        policy(1, None),
        vec![Reply::Full(blocked), Reply::Full(wrong_type)],
    )
    .await;
    let refused = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect_err("refused");
    assert_matches!(refused, Error::Refused(Some(_)));
    assert_eq!(
        provider_status(&refused).and_then(|status| status.code.as_deref()),
        Some("moderation_blocked")
    );
    assert_eq!(
        provider_failure(&refused),
        Some(Failure::ImageGenerationRefused)
    );
    let malformed = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect_err("media type");
    assert_matches!(malformed, Error::Malformed(Malformed::MediaType));
}

#[tokio::test]
async fn image_edit_without_a_media_type_is_rejected_before_sending() {
    let fixture = Fixture::new(policy(1, None), Vec::new()).await;
    let mut request = edit_request();
    request.input_images[0].mime_type.clear();
    let error = fixture
        .client
        .generate_image_edit(&request, deadline())
        .await
        .expect_err("empty media type");
    assert_matches!(
        error,
        Error::InvalidRequest(InvalidRequest::EditMediaType),
        "{error:?}"
    );
    assert!(fixture.server.requests().is_empty());
}

#[tokio::test]
async fn array_containers_in_image_events_are_malformed() {
    let replies = [
        (
            "response.output_item.done",
            r#"{"type":"response.output_item.done","item":[1]}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":["r","completed"]}"#,
        ),
        (
            "image_edit.completed",
            r#"{"type":"image_edit.completed","b64_json":"aGVsbG8=","usage":[1,2,3]}"#,
        ),
    ];
    let fixture = Fixture::new(
        policy(1, None),
        replies
            .iter()
            .map(|event| Reply::Full(stream(&events(&[*event]))))
            .collect(),
    )
    .await;
    let image = ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..ImageGenerationRequest::default()
    };
    for _ in 0..2 {
        let error = fixture
            .client
            .generate_image(&image, deadline())
            .await
            .expect_err("array image event");
        assert_matches!(error, Error::Malformed(_), "{error:?}");
    }
    let error = fixture
        .client
        .generate_image_edit(&edit_request(), deadline())
        .await
        .expect_err("array edit usage");
    assert_matches!(error, Error::Malformed(Malformed::Image), "{error:?}");
}

#[tokio::test]
async fn image_generation_returns_final_image() {
    let item = format!(
        r#"{{"type":"response.output_item.done","item":{{"type":"image_generation_call","status":"completed","result":"{PNG_B64}"}}}}"#
    );
    let done = format!(
        r#"{{"type":"response.completed","response":{{"id":"r","status":"completed","model":"gpt-image-2","usage":{{"input_tokens":1,"output_tokens":2}},"output":[{{"type":"image_generation_call","status":"completed","result":"{PNG_B64}"}}]}}}}"#
    );
    let fixture = Fixture::new(
        policy(1, None),
        vec![Reply::Full(stream(&events(&[
            ("response.output_item.done", &item),
            ("response.completed", &done),
        ])))],
    )
    .await;
    let image = ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..ImageGenerationRequest::default()
    };
    let result = fixture
        .client
        .generate_image(&image, deadline())
        .await
        .expect("image");
    assert_eq!(
        (result.image_data.as_slice(), result.mime_type.as_str()),
        (PNG, "image/png")
    );
    let body = fixture.server.requests()[0].json();
    assert_eq!(body["tools"][0]["output_format"], "png");
    assert_eq!(body["tool_choice"]["type"], "image_generation");
    assert!(fixture.observed.taken()[0].additional_cost_unknown);
}

const HELLO_B64: &str = "aGVsbG8=";

fn image_completed(message: &str) -> String {
    format!(
        r#"{{"type":"response.completed","response":{{"id":"response","status":"completed","output":[{{"type":"image_generation_call","status":"completed","result":"{HELLO_B64}"}}{message}]}}}}"#
    )
}

async fn image_text(events_list: &[(&str, &str)]) -> (String, Vec<u8>) {
    let fixture = Fixture::new(
        policy(1, None),
        vec![Reply::Full(stream(&events(events_list)))],
    )
    .await;
    let image = ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..ImageGenerationRequest::default()
    };
    let result = fixture
        .client
        .generate_image(&image, deadline())
        .await
        .expect("image");
    (result.text, result.image_data)
}

#[tokio::test]
async fn image_terminal_keeps_only_eligible_text() {
    let delta = r#"{"type":"response.output_text.delta","delta":"delta"}"#;
    for (message, expected) in [
        ("", "delta"),
        (
            r#",{"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"canonical"}]}"#,
            "canonical",
        ),
        (
            r#",{"type":"message","status":"incomplete","content":[{"type":"output_text","text":"partial"}]}"#,
            "",
        ),
        (
            r#",{"type":"message","status":"completed","content":[{"type":"output_text","text":"{\"tool_calls\":[]}"}]}"#,
            "",
        ),
    ] {
        let completed = image_completed(message);
        let observed = image_text(&[
            ("response.output_text.delta", delta),
            ("response.completed", &completed),
        ])
        .await;
        assert_eq!(
            observed,
            (expected.to_owned(), b"hello".to_vec()),
            "{message}"
        );
    }
}

#[tokio::test]
async fn image_item_suppression_survives_text_omitting_terminal() {
    let completed = image_completed("");
    let observed = image_text(&[
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"stale"}"#,
        ),
        (
            "response.output_item.done",
            r#"{"type":"response.output_item.done","item":{"type":"message","status":"completed","content":[{"type":"output_text","text":"{\"tool_calls\":[]}"}]}}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","delta":"later"}"#,
        ),
        ("response.completed", &completed),
    ])
    .await;
    assert_eq!(observed, (String::new(), b"hello".to_vec()));
}

#[tokio::test]
async fn malformed_stream_opens_breaker() {
    let broken = stream(&events(&[(
        "response.created",
        r#"{"type":"response.completed"}"#,
    )]));
    let fixture = Fixture::with_breaker(
        policy(1, None),
        Some(breaker()),
        vec![Reply::Full(broken), Reply::Full(answer())],
    )
    .await;
    let first = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("malformed");
    let second = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("open");
    assert_matches!(first, Error::Malformed(Malformed::Event));
    assert_matches!(second, Error::BreakerOpen);
}

async fn wait_for_capture<T>(fixture: &Fixture, call: impl Future<Output = T>) -> T {
    let before = fixture.server.seen();
    let mut call = std::pin::pin!(call);
    let started = std::time::Instant::now();
    let captured = async {
        while fixture.server.seen() == before {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "request not received"
            );
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        () = captured => call.await,
        _ = &mut call => panic!("call completed before the fixture received it"),
    }
}

#[tokio::test(start_paused = true)]
async fn image_edit_honors_parent_deadline() {
    let mut short = policy(1, None);
    short.header_timeout = Duration::from_millis(10);
    let fixture = Fixture::new(short, vec![Reply::Stall(Vec::new())]).await;
    let started = tokio::time::Instant::now();
    let error = wait_for_capture(
        &fixture,
        fixture
            .client
            .generate_image_edit(&edit_request(), started + Duration::from_millis(150)),
    )
    .await
    .expect_err("deadline");
    assert_matches!(error, Error::Deadline);
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert_eq!(fixture.server.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn header_timeouts_count_against_breaker() {
    let mut silent = policy(1, None);
    silent.header_timeout = Duration::from_millis(50);
    let fixture =
        Fixture::with_breaker(silent, Some(breaker()), vec![Reply::Stall(Vec::new())]).await;
    let first = wait_for_capture(&fixture, fixture.client.complete(&request(), deadline()))
        .await
        .expect_err("header timeout");
    assert_matches!(first, Error::Transport(_), "{first:?}");
    let second = fixture
        .client
        .complete(&request(), deadline())
        .await
        .expect_err("breaker open");
    assert_matches!(second, Error::BreakerOpen, "{second:?}");
    assert_eq!(fixture.server.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn deadlines_do_not_count_against_breaker() {
    let fixture = Fixture::with_breaker(
        policy(1, None),
        Some(breaker()),
        vec![
            Reply::Stall(stream_headers()),
            Reply::Stall(stream_headers()),
        ],
    )
    .await;
    for _ in 0..2 {
        let error = wait_for_capture(
            &fixture,
            fixture.client.complete(
                &request(),
                tokio::time::Instant::now() + Duration::from_millis(100),
            ),
        )
        .await
        .expect_err("deadline");
        assert!(error.is_deadline(), "{error:?}");
    }
    assert_eq!(fixture.server.requests().len(), 2);
}

#[tokio::test]
async fn a_stalled_error_body_still_reports_the_status() {
    let partial = b"HTTP/1.1 503 Status\r\nContent-Type: application/json\r\nContent-Length: 4096\r\n\r\n{\"error\":".to_vec();
    let fixture = Fixture::new(policy(1, None), vec![Reply::Stall(partial)]).await;
    let started = std::time::Instant::now();
    let error = fixture
        .client
        .complete(
            &request(),
            tokio::time::Instant::now() + Duration::from_secs(60),
        )
        .await
        .expect_err("status");
    assert_eq!(
        provider_status(&error).map(|status| status.status),
        Some(503)
    );
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn generation_failure_keeps_the_partial_usage_and_search_calls() {
    let failed = r#"{"type":"response.failed","response":{"model":"gpt-5.4-mini","status":"failed","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"output":[{"type":"web_search_call","status":"completed","action":{"type":"search","query":"q"}}]}}"#;
    let fixture = Fixture::new(
        policy(1, None),
        vec![Reply::Full(stream(&events(&[("response.failed", failed)])))],
    )
    .await;
    let error = Generator::generate(&fixture.client, &request(), deadline(), None)
        .await
        .expect_err("failed stream");
    assert_eq!(
        (
            error.result.usage.input,
            error.result.usage.output,
            error.result.web_search_calls
        ),
        (10, 5, 1)
    );
}

#[tokio::test]
async fn generation_past_the_deadline_keeps_the_usage_already_received() {
    let completed = r#"{"type":"response.completed","response":{"model":"gpt-5.4-mini","status":"completed","usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15},"output":[{"type":"web_search_call","status":"completed","action":{"type":"search","query":"q"}}]}}"#;
    let unfinished = [
        stream_headers(),
        events(&[("response.completed", completed)]).into_bytes(),
    ]
    .concat();
    let fixture = Fixture::new(policy(1, None), vec![Reply::Stall(unfinished)]).await;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let error = Generator::generate(&fixture.client, &request(), deadline, None)
        .await
        .expect_err("deadline");
    assert!(
        chatbot_provider::ai::is_deadline_exceeded(&error),
        "{error}"
    );
    assert_eq!(
        (
            error.result.usage.input,
            error.result.usage.output,
            error.result.web_search_calls
        ),
        (10, 5, 1)
    );
}

#[tokio::test]
async fn generation_failure_before_any_attempt_runs_carries_no_earlier_receipt() {
    let fixture = Fixture::with_breaker(
        policy(3, None),
        Some(breaker()),
        vec![Reply::Full(json(500, "{}")), Reply::Full(answer())],
    )
    .await;
    let error = Generator::generate(&fixture.client, &request(), deadline(), None)
        .await
        .expect_err("breaker open");
    assert!(Chain(&error).to_string().contains("breaker"), "{error}");
    assert_eq!(*error.result, CompletionResult::default());
}

fn interrupted(event: &str, data: &str) -> Reply {
    let body = events(&[(event, data)]);
    Reply::Full(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{body}").into_bytes())
}

#[tokio::test]
async fn partial_response_never_starts_a_second_generation() {
    let fixture = Fixture::new(
        policy(3, None),
        vec![
            interrupted(
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","delta":"partial"}"#,
            ),
            Reply::Full(answer()),
        ],
    )
    .await;
    let result = fixture.client.complete(&request(), deadline()).await;
    assert_matches!(result, Err(Error::Transport(_)));
    assert_eq!(fixture.server.seen(), 1);
}

#[tokio::test]
async fn images_have_a_single_post_even_on_status_or_body_failure() {
    let image = ImageGenerationRequest {
        prompt: "cat".to_owned(),
        ..ImageGenerationRequest::default()
    };
    for edit in [true, false] {
        let first = if edit {
            interrupted(
                "image_edit.partial_image",
                r#"{"type":"image_edit.partial_image","partial_image_index":0,"b64_json":"aGVsbG8="}"#,
            )
        } else {
            interrupted(
                "response.output_item.done",
                r#"{"type":"response.output_item.done","item":{"type":"image_generation_call","status":"completed","result":"aGVsbG8="}}"#,
            )
        };
        for reply in [first, Reply::Full(json(503, "{}"))] {
            assert_single_image_post(&image, edit, reply).await;
        }
    }
}

#[tokio::test]
async fn partial_token_fields_do_not_produce_complete_costs() {
    for (fields, reported) in [
        (r#"{"total_tokens":15}"#, false),
        (r#"{"output_tokens":5}"#, false),
        (r#"{"input_tokens":0,"output_tokens":0}"#, true),
    ] {
        let completed = format!(
            r#"{{"type":"response.completed","response":{{"model":"gpt-5.6-terra","status":"completed","usage":{fields},"output":[{{"type":"message","status":"completed","content":[{{"type":"output_text","text":"fine"}}]}}]}}}}"#
        );
        let fixture = Fixture::new(
            policy(1, None),
            vec![Reply::Full(stream(&events(&[(
                "response.completed",
                &completed,
            )])))],
        )
        .await;
        let result = fixture
            .client
            .complete(&request(), deadline())
            .await
            .expect("completion");
        let mut observation = fixture.observed.taken().pop().expect("recorded");
        observation.started_at = std::time::UNIX_EPOCH + Duration::from_hours(499_236);
        assert_eq!(result.usage_reported, reported);
        assert_eq!(observation.usage.reported, reported);
        assert_eq!(
            chatbot_analytics_store::estimate(&observation).complete,
            reported
        );
    }
}

async fn assert_single_image_post(image: &ImageGenerationRequest, edit: bool, reply: Reply) {
    let fixture = Fixture::new(policy(3, None), vec![reply, Reply::Full(answer())]).await;
    let result = if edit {
        fixture
            .client
            .generate_image_edit(&edit_request(), deadline())
            .await
    } else {
        fixture.client.generate_image(image, deadline()).await
    };
    assert_matches!(
        result,
        Err(Error::Transport(_) | Error::Status(_)),
        "{result:?}"
    );
    assert_eq!(fixture.server.seen(), 1);
}
