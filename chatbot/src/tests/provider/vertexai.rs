use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chatbot_draw::{Creator, ImageSettings};
use chatbot_provider::ai::exchange::SharedRecorder;
use chatbot_provider::ai::exchange::fixture::Recorded;
use chatbot_vertexai::{
    Client, Credentials, GeminiSettings, ImageThinkingLevel, Tokens, VertexSettings,
};
use tokio::time::Instant;

use crate::tests::provider::smoke;

const VIDEO_URL: &str = "https://www.youtube.com/watch?v=jNQXAC9IVRw";
const LONG_VIDEO_URL: &str = "https://www.youtube.com/watch?v=iG9CE55wbtY";
const LONG_VIDEO_LENGTH: Duration = Duration::from_secs(1203);
const COUNT_OVERHEAD_TOKENS: i64 = 1024;
const IMAGE_MODEL_DEFAULT: &str = "gemini-nano-banana-3";
const IMAGE_BUDGET: Duration = Duration::from_mins(4);

fn options(label: &'static str, model: String) -> smoke::Options {
    smoke::Options {
        label,
        model,
        require_cache_read: false,
        count_overhead_tokens: COUNT_OVERHEAD_TOKENS,
        video: Some(VIDEO_URL),
        long_video: Some((LONG_VIDEO_URL, LONG_VIDEO_LENGTH)),
    }
}

#[tokio::test]
#[ignore = "billed Vertex AI call; set RUN_VERTEX_LIVE_SMOKE=true"]
async fn vertex_live_smoke() {
    if !smoke::enabled("RUN_VERTEX_LIVE_SMOKE") {
        eprintln!("set RUN_VERTEX_LIVE_SMOKE=true to run billed Vertex AI live smoke");
        return;
    }
    let model = smoke::required("CHAT_MODEL").expect("CHAT_MODEL is required");
    let project = std::env::var("GOOGLE_CLOUD_PROJECT").unwrap_or_default();
    let location = envutil::Env::from_process()
        .get("GOOGLE_CLOUD_LOCATION")
        .unwrap_or("global")
        .to_owned();
    let thinking_level = std::env::var("VERTEX_THINKING_LEVEL").unwrap_or_default();
    let credentials = smoke::required("GOOGLE_APPLICATION_CREDENTIALS")
        .expect("GOOGLE_APPLICATION_CREDENTIALS names a credentials file");
    let account = Credentials::read(Path::new(&credentials)).expect("read vertex ai credentials");
    let settings = VertexSettings {
        base_url: "",
        project: &project,
        location: &location,
        model: &model,
        thinking_level: &thinking_level,
        service_tier: "",
    };
    let client = Client::vertex(
        settings,
        smoke::http(),
        smoke::policy(),
        Arc::new(Tokens::new(account)),
    )
    .expect("Vertex client");
    smoke::run(Arc::new(client), &options("VERTEX_LIVE", model)).await;
}

#[tokio::test]
#[ignore = "billed Gemini API call; set RUN_GEMINI_LIVE_SMOKE=true"]
async fn gemini_api_live_smoke() {
    if !smoke::enabled("RUN_GEMINI_LIVE_SMOKE") {
        eprintln!("set RUN_GEMINI_LIVE_SMOKE=true to run billed Gemini API live smoke");
        return;
    }
    let model = smoke::required("CHAT_MODEL").expect("CHAT_MODEL is required");
    let api_key =
        smoke::secret("GEMINI_API_KEY").expect("GEMINI_API_KEY or GEMINI_API_KEY_FILE is required");
    assert!(
        !api_key.is_empty(),
        "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required"
    );
    let thinking_level = std::env::var("GEMINI_THINKING_LEVEL").unwrap_or_default();
    let settings = GeminiSettings {
        base_url: "",
        api_key: &api_key,
        model: &model,
        thinking_level: &thinking_level,
    };
    let client = Client::gemini(settings, smoke::http(), smoke::policy()).expect("Gemini client");
    smoke::run(Arc::new(client), &options("GEMINI_LIVE", model)).await;
}

#[tokio::test]
#[ignore = "billed Gemini Nano Banana 3 image call; set RUN_GEMINI_IMAGE_LIVE_SMOKE=true"]
async fn gemini_image_live_smoke() {
    if !smoke::enabled("RUN_GEMINI_IMAGE_LIVE_SMOKE") {
        eprintln!(
            "set RUN_GEMINI_IMAGE_LIVE_SMOKE=true to run billed Gemini image generation smoke"
        );
        return;
    }
    let model = env_or("IMAGE_GENERATION_MODEL", IMAGE_MODEL_DEFAULT);
    let api_key =
        smoke::secret("GEMINI_API_KEY").expect("GEMINI_API_KEY or GEMINI_API_KEY_FILE is required");
    assert!(
        !api_key.is_empty(),
        "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required"
    );
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let settings = GeminiSettings {
        base_url: "",
        api_key: &api_key,
        model: &model,
        thinking_level: "low",
    };
    let client = Client::gemini(settings, smoke::http(), smoke::policy())
        .expect("Gemini image client")
        .with_recorder(sink);
    run_image_live_smoke("GEMINI_IMAGE_LIVE", Arc::new(client), recorded, model).await;
}

#[tokio::test]
#[ignore = "billed Vertex Nano Banana 3 image call; set RUN_VERTEX_IMAGE_LIVE_SMOKE=true"]
async fn vertex_image_live_smoke() {
    if !smoke::enabled("RUN_VERTEX_IMAGE_LIVE_SMOKE") {
        eprintln!(
            "set RUN_VERTEX_IMAGE_LIVE_SMOKE=true to run billed Vertex image generation smoke"
        );
        return;
    }
    let model = env_or("IMAGE_GENERATION_MODEL", IMAGE_MODEL_DEFAULT);
    let project = smoke::required("GOOGLE_CLOUD_PROJECT").expect("GOOGLE_CLOUD_PROJECT");
    let credentials = smoke::required("GOOGLE_APPLICATION_CREDENTIALS")
        .expect("GOOGLE_APPLICATION_CREDENTIALS names a credentials file");
    let account = Credentials::read(Path::new(&credentials)).expect("read vertex ai credentials");
    let recorded = Arc::new(Recorded::default());
    let sink: SharedRecorder = recorded.clone();
    let settings = VertexSettings {
        base_url: "",
        project: &project,
        location: "global",
        model: &model,
        thinking_level: "low",
        service_tier: "",
    };
    let client = Client::vertex(
        settings,
        smoke::http(),
        smoke::policy(),
        Arc::new(Tokens::new(account)),
    )
    .expect("Vertex image client")
    .with_recorder(sink);
    run_image_live_smoke("VERTEX_IMAGE_LIVE", Arc::new(client), recorded, model).await;
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

async fn run_image_live_smoke(
    label: &'static str,
    client: Arc<Client>,
    recorded: Arc<Recorded>,
    model: String,
) {
    let size = env_or("IMAGE_GENERATION_SIZE", "2K");
    let creator = Creator::gemini(
        client,
        ImageSettings {
            model: model.clone(),
            edit_model: model,
            size,
            aspect_ratio: env_or("IMAGE_GENERATION_ASPECT_RATIO", ""),
            thinking_level: ImageThinkingLevel::parse(&env_or(
                "IMAGE_GENERATION_THINKING_LEVEL",
                "medium",
            ))
            .expect("valid IMAGE_GENERATION_THINKING_LEVEL"),
            quality: "high".to_owned(),
            moderation: "low".to_owned(),
            grounding_timeout: Duration::from_mins(2),
        },
    );
    let deadline = Instant::now() + IMAGE_BUDGET;
    let grounded = creator
        .ground(
            "Tokyo Tower at golden hour sunset, realistic photograph",
            deadline,
        )
        .await
        .expect("passthrough ground");
    let generated = creator
        .generate(
            &grounded,
            "Generate a clean photograph without watermarks.",
            deadline,
        )
        .await
        .expect("live image generation");
    assert_valid_image(label, "generate", &generated.image);
    let edited = creator
        .edit(
            "Add a small crescent moon in the upper right sky",
            generated.image,
            Instant::now() + IMAGE_BUDGET,
        )
        .await
        .expect("live image edit");
    assert_valid_image(label, "edit", &edited.image);
    report_image_observations(label, &recorded);
}

fn assert_valid_image(
    label: &'static str,
    step: &'static str,
    image: &chatbot_features::types::ImageDownloadResult,
) {
    assert!(
        image.data.len() > 1024,
        "{label} {step}: image too small ({})",
        image.data.len()
    );
    let magic_ok = image.data.starts_with(b"\x89PNG\r\n\x1a\n")
        || image.data.starts_with(b"\xff\xd8\xff")
        || (image.data.len() >= 12
            && &image.data[0..4] == b"RIFF"
            && &image.data[8..12] == b"WEBP");
    assert!(
        magic_ok,
        "{label} {step}: unrecognized image header for mime {}",
        image.mime_type
    );
    eprintln!(
        "{label} {step}: ok mime={} bytes={}",
        image.mime_type,
        image.data.len()
    );
}

fn report_image_observations(label: &'static str, recorded: &Recorded) {
    let observations = recorded.observations();
    assert_eq!(observations.len(), 2, "{label}: expected 2 observations");
    for obs in observations {
        let est = chatbot_analytics_store::estimate(&obs);
        eprintln!(
            "{label} obs: op={} model={} provider={} searches={} in={} out={} reason={} img_out={:?} cost_nd={:?} complete={} ver={}",
            obs.operation,
            obs.model,
            obs.provider.as_str(),
            obs.search_requests,
            obs.usage.input,
            obs.usage.output,
            obs.usage.reasoning_output,
            obs.billing.image.and_then(|img| img.image_output),
            est.nanodollars,
            est.complete,
            est.version,
        );
    }
}
