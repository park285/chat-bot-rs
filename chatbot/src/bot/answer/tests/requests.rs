use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::grounding::{FakeGrounder, Script};
use super::pipeline::ask;
use super::support::{FakeGenerator, FakeMemory, FakeRuntime, locked, parts, settings};
use crate::ai::{
    Citation, CompletionRequest, CompletionResult, Counting, Estimating, Failure, Generation,
    GenerationError, Generator, InputTokenCounter, Role, StatusError, Video, VideoEstimator,
    VideoProcessing,
};
use crate::bot::answer::{Controller, ImagePreparation, Parts, PreparedImage, Settings};
use crate::bot::types::MessageContext;
use crate::platform::digest::sha256_hex;
use crate::platform::observability::Metrics;
use crate::websearch::{Grounder, Grounding};

const GOLDEN: &str = include_str!("../testdata/golden.jsonl");
const DEFAULT_ANSWER: &str = r#"{"response_mode":"answer","answer_body":"끝."}"#;

type Pair = [String; 2];

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Case {
    kind: String,
    prompt: String,
    native: bool,
    grounding: String,
    brief: String,
    sources: Vec<Pair>,
    search_requests: i64,
    room: String,
    user: String,
    session: String,
    thread: String,
    answers: Vec<String>,
    #[serde(flatten)]
    media: Media,
    #[serde(flatten)]
    video: VideoScript,
    expected: Value,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Media {
    image: bool,
    images: Vec<Pair>,
    image_model: String,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct VideoScript {
    #[serde(rename = "video")]
    enabled: bool,
    tokens: u64,
    durations: Vec<u64>,
    limit: i64,
    fixed: i64,
    per_fps: i64,
    agentic_tokens: i64,
    reject_agentic: bool,
}

struct ScriptedGenerator {
    script: VideoScript,
    answers: Mutex<VecDeque<String>>,
    seen: Mutex<Vec<CompletionRequest>>,
}

fn agentic(request: &CompletionRequest) -> bool {
    request
        .videos
        .iter()
        .any(|video| video.processing == VideoProcessing::Agentic)
}

impl Generator for ScriptedGenerator {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
        _operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            locked(&self.seen).push(request.clone());
            if self.script.reject_agentic && agentic(request) {
                let mut status = StatusError::new("responses", 400);
                status.failure = Some(Failure::AgenticVideoUnsupported);
                return Err(GenerationError::new(CompletionResult::default(), status));
            }
            let next = locked(&self.answers).pop_front();
            let text = next.unwrap_or_else(|| DEFAULT_ANSWER.to_owned());
            Ok(CompletionResult {
                text,
                ..CompletionResult::default()
            })
        })
    }

    fn input_token_counter(&self) -> Option<&dyn InputTokenCounter> {
        self.script
            .enabled
            .then_some(self as &dyn InputTokenCounter)
    }

    fn video_estimator(&self) -> Option<&dyn VideoEstimator> {
        self.script.enabled.then_some(self as &dyn VideoEstimator)
    }

    fn supports_video_input(&self) -> bool {
        self.script.enabled
    }
}

impl InputTokenCounter for ScriptedGenerator {
    fn count_input_tokens<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
    ) -> Counting<'a> {
        let case = &self.script;
        let tokens = if case.limit == 0 {
            case.tokens
        } else if agentic(request) {
            u64::try_from(case.fixed + case.agentic_tokens).unwrap_or_default()
        } else {
            let per_fps = f64::from(u32::try_from(case.per_fps).unwrap_or_default());
            let variable = truncate(per_fps * request.video_fps.unwrap_or(1.0));
            u64::try_from(case.fixed).unwrap_or_default() + variable
        };
        Box::pin(std::future::ready(Ok(tokens)))
    }
}

impl VideoEstimator for ScriptedGenerator {
    fn estimate_video_durations<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
    ) -> Estimating<'a> {
        let durations = self
            .script
            .durations
            .iter()
            .take(request.videos.len())
            .map(|seconds| Duration::from_secs(*seconds))
            .collect();
        Box::pin(std::future::ready(Ok(durations)))
    }
}

fn truncate(value: f64) -> u64 {
    format!("{:.0}", value.trunc()).parse().unwrap_or_default()
}

fn citations(pairs: &[Pair]) -> Vec<Citation> {
    pairs
        .iter()
        .map(|[title, url]| Citation {
            title: title.clone(),
            url: url.clone(),
        })
        .collect()
}

impl Case {
    fn settings(&self) -> Settings {
        Settings {
            generation_timeout: Duration::from_mins(1),
            vision_timeout: Duration::from_mins(1),
            image_model: Some(self.media.image_model.clone())
                .filter(|value| !value.trim().is_empty()),
            native_web_search: self.native,
            ..settings()
        }
    }

    fn grounder(&self) -> Option<Arc<dyn Grounder>> {
        let script = match self.grounding.as_str() {
            "none" => return None,
            "failed" => Script::Failed(self.search_requests),
            _ => Script::Found(Grounding {
                brief: self.brief.clone(),
                sources: citations(&self.sources),
                search_requests: self.search_requests,
            }),
        };
        Some(FakeGrounder::new(script) as Arc<dyn Grounder>)
    }

    fn context(&self) -> MessageContext {
        MessageContext {
            room_id: self.room.clone(),
            user_id: self.user.clone(),
            active_session_id: self.session.clone(),
            thread_id: self.thread.clone(),
            canonical_message_id: "m:1".to_owned(),
            ..MessageContext::default()
        }
    }

    fn images(&self) -> Vec<PreparedImage> {
        self.media
            .images
            .iter()
            .map(|[mime_type, data]| PreparedImage {
                data: data.clone().into_bytes(),
                mime_type: mime_type.clone(),
            })
            .collect()
    }

    async fn requests(&self, shared: &Parts<()>) -> Vec<CompletionRequest> {
        let generator = Arc::new(ScriptedGenerator {
            script: self.video.clone(),
            answers: Mutex::new(self.answers.clone().into()),
            seen: Mutex::new(Vec::new()),
        });
        let memory = Arc::new(FakeMemory::default());
        locked(&memory.state).admission_limit = self.video.limit;
        let metrics = Arc::new(Metrics::default());
        let parts = Parts {
            generator: Arc::clone(&generator) as Arc<dyn Generator>,
            composer: Arc::clone(&shared.composer),
            guard: shared.guard.clone(),
            memory,
            renderer: Arc::clone(&shared.renderer),
            messages: Arc::clone(&shared.messages),
            metrics,
            grounder: self.grounder(),
            clock: shared.clock,
        };
        let controller =
            Controller::new(parts, self.settings(), FakeRuntime::default()).expect("controller");
        let context = self.context();
        let request = ask(&context, &self.prompt);
        if self.media.image {
            let images = self.images();
            Box::pin(controller.ask_image(request, async { ImagePreparation::Ready(images) }))
                .await;
        } else {
            Box::pin(controller.ask(request)).await;
        }
        locked(&generator.seen).clone()
    }
}

const fn role(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::Developer => "developer",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

fn video_shape(video: &Video) -> Value {
    let processing = if video.processing == VideoProcessing::Agentic {
        "agentic"
    } else {
        "static"
    };
    let seconds = video.duration.map_or(0, |duration| duration.as_secs());
    json!([video.url, processing, seconds])
}

fn shape(request: &CompletionRequest) -> Value {
    let messages: Vec<Value> = request
        .messages
        .iter()
        .map(|message| {
            json!([
                role(message.role),
                message.content,
                message.cache_breakpoint
            ])
        })
        .collect();
    let videos: Vec<Value> = request.videos.iter().map(video_shape).collect();
    let images: Vec<Value> = request
        .input_images
        .iter()
        .map(|image| {
            json!([
                image.mime_type,
                String::from_utf8_lossy(&image.data),
                image.detail
            ])
        })
        .collect();
    json!({
        "messages": sha256_hex(Value::Array(messages).to_string().as_bytes()),
        "model": request.model,
        "cache_key": request.cache_key,
        "allow_web_search": request.web_search.allowed(),
        "disable_retries": request.disable_retries,
        "max_tool_calls": request.max_tool_calls.map_or(0, std::num::NonZero::get),
        "format": request.response_format.as_ref().map(|format| json!([format.name, format.strict])),
        "videos": videos,
        "fps": request.video_fps.unwrap_or_default(),
        "clip": request.video_clip.map_or([0, 0], |clip| [clip.start().as_millis(), clip.end().as_millis()]),
        "images": images,
    })
}

fn numeric(value: Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(items) => Value::Array(items.into_iter().map(numeric).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key, numeric(value)))
                .collect(),
        ),
        other => other,
    }
}

#[tokio::test]
async fn golden_requests_keep_their_provider_shape() {
    let metrics = Arc::new(Metrics::default());
    let shared = parts(&Arc::new(FakeGenerator::default()), (), &metrics);
    let mut checked = 0;
    for (number, line) in GOLDEN.lines().enumerate() {
        let case: Case =
            serde_json::from_str(line).unwrap_or_else(|error| panic!("line {number}: {error}"));
        if case.kind != "request" {
            continue;
        }
        let shapes: Vec<Value> = case.requests(&shared).await.iter().map(shape).collect();
        assert_eq!(
            numeric(Value::Array(shapes)),
            numeric(case.expected.clone()),
            "line {}",
            number + 1
        );
        checked += 1;
    }
    assert!(checked >= 36, "{checked}");
}
