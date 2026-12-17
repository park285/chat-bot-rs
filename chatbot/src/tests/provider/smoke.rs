use std::num::{NonZeroU32, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chatbot_features::persona::PersonaId;
use chatbot_features::promptcomposer::Composer;
use chatbot_platform::promptguard::{BlockingGuard, Config, Guard};
use chatbot_provider::ai::attempt::Policy;
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Failure, Generator, InputImage, Message, ResponseFormat,
    Role, Video, VideoClip, VideoProcessing, WebSearch, provider_failure,
};
use chatbot_state::prompt::Store;
use chatbot_state::session::Session;
use chatbot_state::session::memoryv2::memtypes::{
    CanonicalState, Role as TurnRole, Timestamp, Turn,
};
use chatbot_state::session::memoryv2::{
    PatchGenerator, PatchInput, build_existing_index, validate_patch,
};
use chatbot_state::testsupport::guard_config;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const CALL_BUDGET: Duration = Duration::from_mins(5);
const RED_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x40, 0x08, 0x06, 0x00, 0x00, 0x00, 0xaa, 0x69, 0x71,
    0xde, 0x00, 0x00, 0x00, 0x64, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0xed, 0xd0, 0x31, 0x11, 0x00,
    0x30, 0x08, 0x00, 0xb1, 0xf7, 0xaf, 0x11, 0x2f, 0x45, 0x07, 0xd7, 0x0c, 0x31, 0x90, 0xa6, 0xde,
    0xcf, 0x12, 0x20, 0x40, 0x80, 0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00, 0x01,
    0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80,
    0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20,
    0x40, 0x80, 0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00, 0x01, 0x02, 0x04, 0x08,
    0x10, 0x20, 0x40, 0x80, 0x00, 0x01, 0x02, 0xee, 0x5b, 0xdc, 0xf6, 0xb1, 0xb4, 0x21, 0x2a, 0xad,
    0x46, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

pub type Outcome = Result<(), String>;

pub struct Options {
    pub label: &'static str,
    pub model: String,
    pub require_cache_read: bool,
    pub count_overhead_tokens: i64,
    pub video: Option<&'static str>,
    pub long_video: Option<(&'static str, Duration)>,
}

pub fn enabled(key: &str) -> bool {
    std::env::var(key).is_ok_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

pub fn secret(key: &str) -> Result<String, String> {
    envutil::Env::from_process()
        .secret(key)
        .map(|secret| secret.map_or_default(|secret| secret.expose().to_owned()))
        .map_err(|error| format!("load {key}: {error}"))
}

pub fn required(key: &str) -> Result<String, String> {
    let value = std::env::var(key).unwrap_or_default().trim().to_owned();
    if value.is_empty() {
        return Err(format!("{key} is required"));
    }
    Ok(value)
}

pub fn http() -> reqwest::Client {
    chatbot_provider::ai::transport::client(Duration::from_secs(5), Duration::from_secs(90), 10)
        .expect("live HTTP client")
}

pub const fn policy() -> Policy {
    Policy {
        max_attempts: NonZeroU32::MIN,
        header_timeout: Duration::from_mins(2),
        hedge_after: None,
        observer: None,
    }
}

fn deadline() -> Instant {
    Instant::now() + CALL_BUDGET
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

type Step = (&'static str, Outcome);

pub async fn run(generator: Arc<dyn Generator>, options: &Options) {
    let mut steps: Vec<Step> = vec![
        (
            "count tokens matches streamed usage",
            count_and_cache(generator.as_ref(), options).await,
        ),
        (
            "required web search with structured output",
            required_search(generator.as_ref(), options).await,
        ),
        ("image input", image_input(generator.as_ref()).await),
    ];
    steps.extend(video_steps(generator.as_ref(), options).await);
    steps.push((
        "memory patch generation",
        memory_patch(&generator, options).await,
    ));
    let failures: Vec<String> = steps
        .into_iter()
        .filter_map(|(step, outcome)| outcome.err().map(|error| format!("{step}: {error}")))
        .collect();
    assert_eq!(
        failures,
        Vec::<String>::new(),
        "{} live smoke failed",
        options.label
    );
}

async fn video_steps(generator: &dyn Generator, options: &Options) -> Vec<Step> {
    let mut steps = Vec::new();
    if let Some(url) = options.video {
        steps.push(("video input", video_input(generator, options, url).await));
    }
    if let Some((url, length)) = options.long_video {
        steps.push((
            "agentic long video input",
            agentic_video(generator, options, url, length).await,
        ));
        steps.push((
            "clipped long video input",
            clipped_video(generator, options, url, length).await,
        ));
    }
    steps
}

pub async fn production_request(question: &str) -> Result<CompletionRequest, String> {
    let root = repo_root();
    let prompts = Store::from_path(&root.join("configs/prompts.ko.yml"))
        .map_err(|error| format!("load production prompts: {error}"))?;
    let personas = Store::from_path(&root.join("configs/personas.yml"))
        .map_err(|error| format!("load production personas: {error}"))?;
    let guard = Guard::new(Config {
        enabled: true,
        use_embedded_defaults: true,
        cache_max_size: 100,
        cache_ttl: Duration::from_hours(1),
        ..guard_config()
    })
    .map_err(|error| format!("create prompt guard: {error}"))?;
    let guard = BlockingGuard::new(Arc::new(guard), NonZeroUsize::MIN, Duration::from_secs(30));
    let composer = Composer::new(Arc::new(prompts), &personas, "", guard)
        .map_err(|error| format!("build composer: {error}"))?;
    let messages = composer
        .compose(PersonaId::Default, &Session::default(), question)
        .await
        .map_err(|error| format!("compose production prompt: {error}"))?;
    let raw = std::fs::read(root.join("configs/schemas/bot.json"))
        .map_err(|error| format!("read production bot schema: {error}"))?;
    let schema: Map<String, Value> = serde_json::from_slice(&raw)
        .map_err(|error| format!("decode production bot schema: {error}"))?;
    Ok(CompletionRequest {
        messages,
        web_search: WebSearch::Allowed,
        disable_retries: true,
        response_format: Some(ResponseFormat {
            name: "bot_response".to_owned(),
            schema,
            strict: true,
        }),
        ..CompletionRequest::default()
    })
}

async fn complete(
    generator: &dyn Generator,
    request: &CompletionRequest,
) -> Result<CompletionResult, String> {
    generator
        .generate(request, deadline(), None)
        .await
        .map_err(|error| format!("generate: {error}"))
}

async fn count(generator: &dyn Generator, request: &CompletionRequest) -> Result<i64, String> {
    let tokens = generator
        .input_token_counter()
        .ok_or("provider does not count input tokens")?;
    let counted = tokens
        .count_input_tokens(request, deadline())
        .await
        .map_err(|error| format!("count input tokens: {error}"))?;
    i64::try_from(counted).map_err(|_| "input token count overflows".to_owned())
}

fn json_object(text: &str) -> Outcome {
    serde_json::from_str::<Map<String, Value>>(text)
        .map(drop)
        .map_err(|error| {
            format!(
                "answer is not a JSON object: {error} ({} bytes)",
                text.len()
            )
        })
}

fn allowed_gap(usage_input: i64, options: &Options) -> i64 {
    (usage_input / 10).max(options.count_overhead_tokens)
}

async fn count_and_cache(generator: &dyn Generator, options: &Options) -> Outcome {
    let request =
        production_request("한국어 맞춤법에서 '되'와 '돼'를 구분하는 방법을 짧게 알려줘.").await?;
    let counted = count(generator, &request).await?;
    let first = complete(generator, &request).await?;
    json_object(&first.text)?;
    let second = complete(generator, &request).await?;
    json_object(&second.text)?;
    eprintln!(
        "{} count_tokens={counted} first_usage={:?} second_usage={:?}",
        options.label, first.usage, second.usage
    );
    let allowed = allowed_gap(first.usage.input, options);
    if (first.usage.input - counted).abs() > allowed {
        return Err(format!(
            "count_tokens={counted} differs from usage input={} by more than {allowed}",
            first.usage.input
        ));
    }
    if options.require_cache_read && second.usage.cached_input == 0 {
        return Err(format!(
            "second identical request read no prompt cache: {:?}",
            second.usage
        ));
    }
    Ok(())
}

async fn required_search(generator: &dyn Generator, options: &Options) -> Outcome {
    let mut request = production_request(
        "오늘 기준 가장 최근에 발표된 Go 언어 정식 버전 번호를 출처와 함께 알려줘.",
    )
    .await?;
    request.web_search = WebSearch::Required;
    request.max_tool_calls = NonZeroU32::new(3);
    let started = Instant::now();
    let result = complete(generator, &request).await?;
    eprintln!(
        "{} search duration={:?} searches={} citations={} usage={:?}",
        options.label,
        started.elapsed(),
        result.web_search_calls,
        result.citations.len(),
        result.usage
    );
    json_object(&result.text)?;
    if result.citations.is_empty() {
        return Err("web search answer has no normalized citations".to_owned());
    }
    Ok(())
}

fn single_string_schema(field: &str) -> Map<String, Value> {
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {field: {"type": "string"}},
        "required": [field],
    });
    schema.as_object().cloned().unwrap_or_default()
}

fn structured(question: &str, field: &str) -> CompletionRequest {
    CompletionRequest {
        messages: vec![Message::new(Role::User, question)],
        response_format: Some(ResponseFormat {
            name: field.to_owned(),
            schema: single_string_schema(field),
            strict: true,
        }),
        ..CompletionRequest::default()
    }
}

fn field(text: &str, name: &str) -> Result<String, String> {
    let decoded: Map<String, Value> =
        serde_json::from_str(text).map_err(|error| format!("decode answer: {error}"))?;
    decoded
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("answer has no string {name}"))
}

async fn image_input(generator: &dyn Generator) -> Outcome {
    let mut request = structured(
        "이 이미지의 단색 배경은 무슨 색인가? 영어 소문자 색 이름 하나로 답하라.",
        "color",
    );
    request.input_images = vec![InputImage {
        data: RED_PNG.to_vec().into(),
        mime_type: "image/png".to_owned(),
        detail: String::new(),
    }];
    let result = complete(generator, &request).await?;
    let color = field(&result.text, "color")?;
    if !color.to_lowercase().contains("red") {
        return Err(format!("image answer = {color:?}, want red"));
    }
    Ok(())
}

async fn video_input(generator: &dyn Generator, options: &Options, url: &str) -> Outcome {
    let mut request = structured(
        "이 영상에 등장하는 동물을 영어 소문자 한 단어로 답하라.",
        "animal",
    );
    request.videos = vec![Video::new(url)];
    let counted = count(generator, &request).await?;
    let started = Instant::now();
    let result = complete(generator, &request).await?;
    eprintln!(
        "{} video duration={:?} count_tokens={counted} usage={:?}",
        options.label,
        started.elapsed(),
        result.usage
    );
    let allowed = allowed_gap(result.usage.input, options);
    if result.usage.input - counted > allowed {
        return Err(format!(
            "video count_tokens={counted} undercounts usage input={} by more than {allowed}",
            result.usage.input
        ));
    }
    json_object(&result.text)
}

async fn estimate(
    generator: &dyn Generator,
    request: &CompletionRequest,
    want: Duration,
) -> Outcome {
    let estimator = generator
        .video_estimator()
        .ok_or("provider does not estimate video durations")?;
    let durations = estimator
        .estimate_video_durations(request, deadline())
        .await
        .map_err(|error| format!("estimate video durations: {error}"))?;
    let within = |found: Duration| found >= want * 8 / 10 && found <= want * 12 / 10;
    match durations.as_slice() {
        [found] if within(*found) => Ok(()),
        _ => Err(format!(
            "estimated durations = {durations:?}, want within 20% of {want:?}"
        )),
    }
}

async fn agentic_video(
    generator: &dyn Generator,
    options: &Options,
    url: &str,
    length: Duration,
) -> Outcome {
    let mut request = structured(
        "이 영상에서 발표자가 주장하는 핵심을 한국어 한 문장으로 답하라.",
        "claim",
    );
    request.videos = vec![Video::new(url)];
    request.disable_retries = true;
    estimate(generator, &request, length).await?;
    request.videos[0].processing = VideoProcessing::Agentic;
    let counted = count(generator, &request).await?;
    let result = match generator.generate(&request, deadline(), None).await {
        Ok(result) => result,
        Err(error) if provider_failure(&error) == Some(Failure::AgenticVideoUnsupported) => {
            eprintln!(
                "{} skipped agentic video: {} rejects it",
                options.label, options.model
            );
            return Ok(());
        }
        Err(error) => return Err(format!("generate agentic video: {error}")),
    };
    eprintln!(
        "{} agentic video count_tokens={counted} usage={:?}",
        options.label, result.usage
    );
    json_object(&result.text)
}

async fn clipped_video(
    generator: &dyn Generator,
    options: &Options,
    url: &str,
    length: Duration,
) -> Outcome {
    let start = length / 2;
    let span = Duration::from_mins(1);
    let clip = VideoClip::new(start, start + span).ok_or("clip is empty")?;
    let mut request = structured(
        "이 영상 구간에서 발표자가 하는 말을 한국어 한 문장으로 요약하라.",
        "summary",
    );
    request.videos = vec![Video::new(url)];
    request.video_clip = Some(clip);
    request.disable_retries = true;
    estimate(generator, &request, span).await?;
    let counted = count(generator, &request).await?;
    let result = complete(generator, &request).await?;
    eprintln!(
        "{} clipped video count_tokens={counted} usage={:?}",
        options.label, result.usage
    );
    let allowed = allowed_gap(result.usage.input, options);
    if result.usage.input - counted > allowed {
        return Err(format!(
            "clip count_tokens={counted} undercounts usage input={} by more than {allowed}",
            result.usage.input
        ));
    }
    json_object(&result.text)
}

fn turn(turn_id: i64, role: TurnRole, content: &str) -> Turn {
    Turn {
        turn_id,
        exchange_id: 1,
        role,
        content: content.to_owned(),
        created_at: Timestamp::default(),
        replay_tokens_est: 0,
        persona: None,
    }
}

async fn memory_patch(generator: &Arc<dyn Generator>, options: &Options) -> Outcome {
    let patches = PatchGenerator::new(
        Arc::clone(generator),
        options.model.clone(),
        Duration::from_mins(2),
    )
    .map_err(|error| format!("create patch generator: {error}"))?;
    let turns = [
        turn(
            1,
            TurnRole::User,
            "앞으로 답변은 항상 존댓말로 짧게 해줘. 나는 Go 백엔드 개발자야.",
        ),
        turn(
            2,
            TurnRole::Assistant,
            "알겠습니다. 앞으로 존댓말로 짧게 답변드리겠습니다.",
        ),
    ];
    let state = CanonicalState::default();
    let index = build_existing_index(&state);
    let request = patches
        .request(PatchInput {
            state: &state,
            index: &index,
            turns: &turns,
        })
        .map_err(|error| format!("build patch request: {error}"))?;
    let text = patches
        .complete(&request, deadline())
        .await
        .map_err(|error| format!("generate patch: {error}"))?;
    let patch = patches
        .parse(&text)
        .map_err(|error| format!("parse patch: {error}"))?;
    validate_patch(&patch, &state, &turns).map_err(|error| format!("validate patch: {error}"))
}
