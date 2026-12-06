use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use base64ct::{Base64, Encoding};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::token_reply;
use crate::ai::exchange::SharedRecorder;
use crate::ai::exchange::tests::support::{Recorded, Reply, Stub, deadline, http, policy};
use crate::ai::{
    CompletionRequest, CompletionResult, Failure, InputImage, Message, ResponseFormat, Role, Video,
    VideoClip, VideoProcessing, WebSearch, provider_status, provider_transport,
};
use crate::platform::analytics::Observation;
use crate::platform::errorchain::Chain;
use crate::tests::support::json::canonical;
use crate::vertexai::{
    Client, CountError, DurationError, GeminiSettings, Invalid, ProviderError, VertexSettings,
    VideoCountError,
};

const GOLDEN: &str = include_str!("../testdata/golden.jsonl");
const DEFAULT_CHUNK: &str = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":1,"totalTokenCount":4,"promptTokensDetails":[{"modality":"VIDEO","tokenCount":30}],"toolUsePromptTokensDetails":[{"modality":"VIDEO","tokenCount":9}]},"modelVersion":"served-model"}"#;

#[derive(Deserialize)]
struct Line {
    name: String,
    op: String,
    case: Case,
    want: Want,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Case {
    provider: String,
    thinking: String,
    tier: String,
    location: String,
    messages: Vec<CaseMessage>,
    images: Vec<CaseImage>,
    videos: Vec<String>,
    processing: Vec<String>,
    fps: f64,
    clip_start_ms: u64,
    clip_end_ms: u64,
    web: String,
    model: String,
    schema: Option<Map<String, Value>>,
    chunks: Vec<String>,
    raw_stream: String,
    status: u16,
    error_body: String,
    count_body: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CaseMessage {
    role: String,
    content: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CaseImage {
    b64: String,
    mime: String,
}

#[derive(Deserialize, Default, Debug, PartialEq, Eq)]
#[serde(default)]
struct Want {
    paths: Vec<String>,
    bodies: Vec<String>,
    error: String,
    classes: Vec<String>,
    result: Option<WantResult>,
    count: u64,
    durations: Vec<u64>,
    observation: Option<WantObservation>,
}

#[derive(Deserialize, Default, Debug, PartialEq, Eq)]
#[serde(default)]
struct WantResult {
    text: String,
    model: String,
    input: i64,
    output: i64,
    total: i64,
    cached: i64,
    reasoning: i64,
    tool_use: i64,
    service_tier: String,
    web_search_calls: i64,
    additional_cost_unknown: bool,
    citations: Vec<WantCitation>,
    video_urls: Vec<String>,
}

#[derive(Deserialize, Default, Debug, PartialEq, Eq)]
#[serde(default)]
struct WantCitation {
    title: String,
    url: String,
}

#[derive(Deserialize, Default, Debug, PartialEq, Eq)]
#[serde(default)]
struct WantObservation {
    outcome: String,
    provider: String,
    model: String,
    region: String,
    operation: String,
    reported: bool,
    input: i64,
    output: i64,
    cached_input: i64,
    cache_write: i64,
    reasoning_output: i64,
    search_requests: i64,
    additional_cost_unknown: bool,
    service_tier: String,
}

fn role(name: &str) -> Role {
    match name {
        "system" => Role::System,
        "developer" => Role::Developer,
        "assistant" => Role::Assistant,
        _ => Role::User,
    }
}

fn video(case: &Case, index: usize) -> Video {
    let mut video = Video::new(case.videos[index].as_str());
    if case.processing.get(index).map(String::as_str) == Some("agentic") {
        video.processing = VideoProcessing::Agentic;
    }
    video
}

fn request(case: &Case) -> CompletionRequest {
    CompletionRequest {
        messages: case
            .messages
            .iter()
            .map(|message| Message::new(role(&message.role), message.content.as_str()))
            .collect(),
        input_images: case
            .images
            .iter()
            .map(|image| InputImage {
                data: Base64::decode_vec(&image.b64)
                    .expect("golden image base64")
                    .into(),
                mime_type: image.mime.clone(),
                detail: String::new(),
            })
            .collect(),
        videos: (0..case.videos.len())
            .map(|index| video(case, index))
            .collect(),
        video_fps: (case.fps != 0.0).then_some(case.fps),
        video_clip: VideoClip::new(
            Duration::from_millis(case.clip_start_ms),
            Duration::from_millis(case.clip_end_ms),
        ),
        web_search: match case.web.as_str() {
            "allowed" => WebSearch::Allowed,
            "required" => WebSearch::Required,
            _ => WebSearch::Disabled,
        },
        model: crate::ai::specified(&case.model),
        response_format: case.schema.clone().map(|schema| ResponseFormat {
            name: "answer".to_owned(),
            schema,
            strict: true,
        }),
        ..CompletionRequest::default()
    }
}

fn reply(case: &Case, op: &str) -> Reply {
    if case.status != 0 {
        return Reply::json(case.status, &case.error_body);
    }
    if op != "complete" {
        let body = if case.count_body.is_empty() {
            r#"{"totalTokens":4321}"#
        } else {
            &case.count_body
        };
        return Reply::json(200, body);
    }
    if !case.raw_stream.is_empty() {
        return Reply::events(case.raw_stream.clone());
    }
    let chunks = if case.chunks.is_empty() {
        vec![DEFAULT_CHUNK.to_owned()]
    } else {
        case.chunks.clone()
    };
    Reply::events(super::framed(&chunks))
}

fn client(case: &Case, base: &str, token_url: &str) -> Client {
    if case.provider == "gemini" {
        let settings = GeminiSettings {
            base_url: base,
            api_key: "golden-key",
            model: "gemini-probe-model",
            thinking_level: &case.thinking,
        };
        return Client::gemini(settings, http(), policy(1, None)).expect("gemini client");
    }
    let settings = VertexSettings {
        base_url: base,
        project: "probe-project",
        location: if case.location.is_empty() {
            "global"
        } else {
            &case.location
        },
        model: "gemini-probe-model",
        thinking_level: &case.thinking,
        service_tier: &case.tier,
    };
    Client::vertex(settings, http(), policy(1, None), super::tokens(token_url))
        .expect("vertex client")
}

fn chain<'a>(error: &'a (dyn Error + 'static)) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    std::iter::successors(Some(error), |current: &&'a (dyn Error + 'static)| {
        (*current).source()
    })
}

fn class_of(current: &(dyn Error + 'static)) -> Option<&'static str> {
    if let Some(provider) = current.downcast_ref::<ProviderError>() {
        return Some(if matches!(provider, ProviderError::Deadline(_)) {
            "deadline"
        } else {
            "provider"
        });
    }
    let invalid = current.downcast_ref::<Invalid>().is_some()
        || matches!(
            current.downcast_ref::<CountError>(),
            Some(CountError::Invalid)
        )
        || matches!(
            current.downcast_ref::<VideoCountError>(),
            Some(VideoCountError::Invalid)
        );
    if invalid {
        return Some("invalid");
    }
    (current.downcast_ref::<Failure>() == Some(&Failure::AgenticVideoUnsupported))
        .then_some("agentic_unsupported")
}

fn class_names(error: &(dyn Error + 'static), found: &mut Vec<String>) {
    found.extend(chain(error).filter_map(class_of).map(str::to_owned));
    found.extend(provider_status(error).map(|status| format!("status:{}", status.status)));
    found.extend(provider_transport(error).map(|_| "net".to_owned()));
}

fn classes(error: &(dyn Error + 'static)) -> Vec<String> {
    let mut found = Vec::new();
    match error.downcast_ref::<DurationError>() {
        Some(DurationError::Counts(errors)) => errors
            .iter()
            .for_each(|error| class_names(error, &mut found)),
        _ => class_names(error, &mut found),
    }
    found.sort();
    found.dedup();
    found
}

fn result_of(result: &CompletionResult) -> WantResult {
    WantResult {
        text: result.text.clone(),
        model: result.model.clone(),
        input: result.usage.input,
        output: result.usage.output,
        total: result.usage.total,
        cached: result.usage.cached_input,
        reasoning: result.usage.reasoning_output,
        tool_use: result.usage.tool_use_input,
        service_tier: result.billing.service_tier.clone(),
        web_search_calls: result.web_search_calls,
        additional_cost_unknown: result.additional_cost_unknown,
        citations: result
            .citations
            .iter()
            .map(|citation| WantCitation {
                title: citation.title.clone(),
                url: citation.url.clone(),
            })
            .collect(),
        video_urls: result.input_video_urls.clone(),
    }
}

fn observation_of(observation: &Observation) -> WantObservation {
    WantObservation {
        outcome: observation
            .outcome
            .map_or_else(String::new, |outcome| outcome.as_str().to_owned()),
        provider: observation.provider.as_str().to_owned(),
        model: observation.model.clone(),
        region: observation.region.clone(),
        operation: observation.operation.clone(),
        reported: observation.usage.reported,
        input: observation.usage.input,
        output: observation.usage.output,
        cached_input: observation.usage.cached_input,
        cache_write: observation.usage.cache_write,
        reasoning_output: observation.usage.reasoning_output,
        search_requests: observation.search_requests,
        additional_cost_unknown: observation.additional_cost_unknown,
        service_tier: observation.billing.service_tier.clone(),
    }
}

async fn outcome(client: &Client, line: &Line) -> Want {
    let request = request(&line.case);
    let mut want = Want::default();
    let failure: Option<Box<dyn Error>> = match line.op.as_str() {
        "complete" => match client.complete(&request, deadline(), None).await {
            Ok(result) => {
                want.result = Some(result_of(&result));
                None
            }
            Err(error) => {
                want.result = Some(result_of(&error.result));
                Some(Box::new(error))
            }
        },
        "count" => client
            .count_input_tokens(&request, deadline())
            .await
            .map(|count| want.count = count)
            .err()
            .map(|error| Box::new(error) as Box<dyn Error>),
        _ => client
            .estimate_video_durations(&request, deadline())
            .await
            .map(|durations| {
                want.durations = durations
                    .iter()
                    .map(|duration| u64::try_from(duration.as_millis()).expect("millis"))
                    .collect();
            })
            .err()
            .map(|error| Box::new(error) as Box<dyn Error>),
    };
    if let Some(error) = failure {
        want.error = Chain(&*error).to_string();
        want.classes = classes(error.as_ref());
    }
    want
}

async fn replay(line: &Line) {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![reply(&line.case, &line.op)]).await;
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let client = client(&line.case, &format!("{}/", stub.url), &token.url).with_recorder(sink);
    let mut actual = outcome(&client, line).await;
    let captured = stub.captured();
    let paths: Vec<String> = captured
        .iter()
        .map(|request| request.target.clone())
        .collect();
    let bodies: Vec<String> = captured
        .into_iter()
        .map(|request| String::from_utf8(request.body).expect("utf-8 body"))
        .collect();
    assert_eq!(
        requests(&paths, &bodies),
        requests(&line.want.paths, &line.want.bodies),
        "{} {}",
        line.name,
        line.op
    );
    actual.paths.clone_from(&line.want.paths);
    actual.bodies.clone_from(&line.want.bodies);
    actual.observation = recorded.observations().first().map(observation_of);
    assert_eq!(actual, line.want, "{} {}", line.name, line.op);
}

fn requests(paths: &[String], bodies: &[String]) -> Vec<(String, String)> {
    assert_eq!(paths.len(), bodies.len());
    let mut pairs: Vec<(String, String)> = bodies
        .iter()
        .map(|body| canonical(body))
        .zip(paths.iter().cloned())
        .collect();
    pairs.sort();
    pairs
}

#[tokio::test]
async fn golden_cases_replay_identically() {
    let lines: Vec<Line> = GOLDEN
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden line"))
        .collect();
    assert!(lines.len() > 300, "{}", lines.len());
    for line in &lines {
        replay(line).await;
    }
}
