use super::{Fixture, assert_contains};
use crate::config::{ChatProvider, DEFAULT_VERTEX_CHAT_MODEL, Error, ImageProvider, WebSearch};
use std::assert_matches;

fn vertex() -> Fixture {
    let mut fixture = Fixture::new();
    fixture
        .set("CHAT_PROVIDER", "vertex")
        .set("GOOGLE_CLOUD_PROJECT", "project-1")
        .set("GOOGLE_CLOUD_LOCATION", "GLOBAL");
    fixture
}

#[test]
fn vertex_defaults_and_requirements() {
    let config = vertex().config();
    assert_eq!(config.chat.provider, ChatProvider::Vertex);
    assert_eq!(config.chat.vertex.location, "global");
    assert_eq!(config.chat.vertex.thinking_level, "low");
    assert_eq!(config.chat.vertex.service_tier, "standard");
    assert_eq!(config.ai.chat_model, DEFAULT_VERTEX_CHAT_MODEL);
    let missing = vertex()
        .unset("GOOGLE_CLOUD_PROJECT")
        .unset("GOOGLE_CLOUD_LOCATION")
        .problems();
    assert_contains(
        &missing,
        "GOOGLE_CLOUD_PROJECT is required when CHAT_PROVIDER=vertex",
    );
    assert_contains(
        &missing,
        "GOOGLE_CLOUD_LOCATION is required when CHAT_PROVIDER=vertex",
    );
    let regional = vertex()
        .set("GOOGLE_CLOUD_LOCATION", "us-central1")
        .set("VERTEX_THINKING_LEVEL", "max")
        .set("VERTEX_SERVICE_TIER", "flex")
        .problems();
    assert_contains(
        &regional,
        "GOOGLE_CLOUD_LOCATION must be global when CHAT_PROVIDER=vertex",
    );
    assert_contains(
        &regional,
        "VERTEX_THINKING_LEVEL must be low, medium, or high",
    );
    assert_contains(
        &regional,
        "VERTEX_SERVICE_TIER must be standard or priority",
    );
    vertex().set("VERTEX_SERVICE_TIER", "PRIORITY").config();
}

#[test]
fn unknown_provider_fails_to_load() {
    let failures = Fixture::new().set("CHAT_PROVIDER", "mistral").failures();
    assert_eq!(
        failures,
        ["load CHAT_PROVIDER: CHAT_PROVIDER must be openai, vertex, anthropic, or gemini"]
    );
}

#[test]
fn anthropic_requires_key_model_and_known_effort() {
    let problems = Fixture::new()
        .set("CHAT_PROVIDER", "anthropic")
        .set("ANTHROPIC_EFFORT", "extreme")
        .problems();
    assert_contains(
        &problems,
        "ANTHROPIC_API_KEY or ANTHROPIC_API_KEY_FILE is required when CHAT_PROVIDER=anthropic",
    );
    assert_contains(
        &problems,
        "CHAT_MODEL is required when CHAT_PROVIDER=anthropic",
    );
    assert_contains(
        &problems,
        "ANTHROPIC_EFFORT must be low, medium, high, xhigh, or max",
    );
    let mut fixture = Fixture::new();
    let key = fixture.secret_file("anthropic-key", "anthropic-secret", 0o600);
    let config = fixture
        .set("CHAT_PROVIDER", "anthropic")
        .set("ANTHROPIC_API_KEY_FILE", &key)
        .set("CHAT_MODEL", "claude-opus-5-5")
        .set("ANTHROPIC_EFFORT", " XHIGH ")
        .config();
    assert_eq!(config.chat.anthropic.api_key.expose(), "anthropic-secret");
    assert_eq!(config.chat.anthropic.effort, "xhigh");
}

#[test]
fn gemini_requires_key_model_and_known_thinking_level() {
    let problems = Fixture::new()
        .unset("GEMINI_API_KEY")
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_THINKING_LEVEL", "max")
        .problems();
    assert_contains(
        &problems,
        "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required when CHAT_PROVIDER=gemini",
    );
    assert_contains(
        &problems,
        "CHAT_MODEL is required when CHAT_PROVIDER=gemini",
    );
    assert_contains(
        &problems,
        "GEMINI_THINKING_LEVEL must be low, medium, or high",
    );
    Fixture::new()
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_API_KEY", "gemini-key")
        .set("CHAT_MODEL", "gemini-4-neon")
        .config();
}

#[test]
fn chat_models_stay_within_provider_family() {
    let openai = Fixture::new()
        .set("CHAT_MODEL", "claude-opus-5-5")
        .set("IMAGE_VISION_MODEL", "Claude-haiku")
        .problems();
    assert_contains(
        &openai,
        "CHAT_MODEL must not be a claude-* model when CHAT_PROVIDER=openai",
    );
    assert_contains(
        &openai,
        "IMAGE_VISION_MODEL must not be a claude-* model when CHAT_PROVIDER=openai",
    );
    let anthropic = Fixture::new()
        .set("CHAT_PROVIDER", "anthropic")
        .set("ANTHROPIC_API_KEY", "key")
        .set("CHAT_MODEL", "gpt-5.6-terra")
        .problems();
    assert_contains(
        &anthropic,
        "CHAT_MODEL must be a claude-* model when CHAT_PROVIDER=anthropic",
    );
}

#[test]
fn openai_key_is_required_only_for_openai_chat_or_draw() {
    let problems = Fixture::new().unset("OPENAI_API_KEY").problems();
    assert_eq!(
        problems,
        ["OPENAI_API_KEY or OPENAI_API_KEY_FILE is required for openai chat or openai draw"]
    );
    let mut gemini_draw = Fixture::new();
    gemini_draw
        .unset("OPENAI_API_KEY")
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_API_KEY", "key")
        .set("CHAT_MODEL", "gemini-4-neon");
    let config = gemini_draw.config();
    assert!(!config.requires_openai_client());
    assert_eq!(config.image.provider, ImageProvider::Gemini);

    let openai_draw = Fixture::new()
        .unset("OPENAI_API_KEY")
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_API_KEY", "key")
        .set("CHAT_MODEL", "gemini-4-neon")
        .set("IMAGE_PROVIDER", "openai")
        .problems();
    assert_eq!(
        openai_draw,
        ["OPENAI_API_KEY or OPENAI_API_KEY_FILE is required for openai chat or openai draw"]
    );

    let mut disabled = Fixture::new();
    disabled
        .disable_worker("draw")
        .unset("OPENAI_API_KEY")
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_API_KEY", "key")
        .set("CHAT_MODEL", "gemini-4-neon");
    assert!(!disabled.config().requires_openai_client());
}

#[test]
fn image_provider_requirements_and_defaults() {
    let unknown = Fixture::new().set("IMAGE_PROVIDER", "flux").failures();
    assert_eq!(
        unknown,
        ["load IMAGE_PROVIDER: IMAGE_PROVIDER must be gemini, vertex, or openai"]
    );
    let missing_gemini = Fixture::new().unset("GEMINI_API_KEY").problems();
    assert_contains(
        &missing_gemini,
        "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required when IMAGE_PROVIDER=gemini",
    );
    let missing_vertex = Fixture::new().set("IMAGE_PROVIDER", "vertex").problems();
    assert_contains(
        &missing_vertex,
        "GOOGLE_CLOUD_PROJECT is required when IMAGE_PROVIDER=vertex",
    );
    assert_contains(
        &missing_vertex,
        "GOOGLE_CLOUD_LOCATION is required when IMAGE_PROVIDER=vertex",
    );
    let vertex_config = Fixture::new()
        .set("IMAGE_PROVIDER", "vertex")
        .set("GOOGLE_CLOUD_PROJECT", "project-1")
        .set("GOOGLE_CLOUD_LOCATION", "global")
        .config();
    assert_eq!(vertex_config.image.provider, ImageProvider::Vertex);
    assert_eq!(vertex_config.image.generation_model, "gemini-nano-banana-3");
    assert_eq!(vertex_config.image.edit_model, "gemini-nano-banana-3");
    assert!(vertex_config.requires_vertex_credentials());
}

#[test]
fn image_provider_rejects_mismatched_model_families() {
    let mismatched_gemini = Fixture::new()
        .set("IMAGE_GENERATION_MODEL", "gpt-5.6-terra")
        .set("IMAGE_EDIT_MODEL", "gpt-image-2")
        .problems();
    assert_contains(
        &mismatched_gemini,
        "IMAGE_GENERATION_MODEL must be a gemini-* model when IMAGE_PROVIDER is gemini or vertex",
    );
    assert_contains(
        &mismatched_gemini,
        "IMAGE_EDIT_MODEL must be a gemini-* model when IMAGE_PROVIDER is gemini or vertex",
    );

    let mismatched_openai = Fixture::new()
        .set("IMAGE_PROVIDER", "openai")
        .set("IMAGE_GENERATION_MODEL", "gemini-nano-banana-3")
        .set("IMAGE_EDIT_MODEL", "claude-sonnet-4-5")
        .problems();
    assert_contains(
        &mismatched_openai,
        "IMAGE_GENERATION_MODEL must not be a gemini-* or claude-* model when IMAGE_PROVIDER=openai",
    );
    assert_contains(
        &mismatched_openai,
        "IMAGE_EDIT_MODEL must not be a gemini-* or claude-* model when IMAGE_PROVIDER=openai",
    );
}

#[test]
fn web_search_modes() {
    assert_eq!(
        Fixture::new()
            .set("WEB_SEARCH_MODE", "disabled")
            .config()
            .web_search,
        WebSearch::Disabled
    );
    for removed in ["selective_isolated", "anthropic_messages"] {
        let problems = Fixture::new().set("WEB_SEARCH_MODE", removed).problems();
        assert_eq!(
            problems,
            ["WEB_SEARCH_MODE must be disabled or native"],
            "{removed}"
        );
    }
}

#[test]
fn toss_invest_requires_credentials_only_when_enabled() {
    assert!(Fixture::new().config().toss_invest.is_none());
    let problems = Fixture::new().set("TOSSINVEST_ENABLED", "true").problems();
    assert_contains(
        &problems,
        "TOSSINVEST_CLIENT_ID or TOSSINVEST_CLIENT_ID_FILE is required when TOSSINVEST_ENABLED=true",
    );
    assert_contains(
        &problems,
        "TOSSINVEST_CLIENT_SECRET or TOSSINVEST_CLIENT_SECRET_FILE is required when TOSSINVEST_ENABLED=true",
    );
    let config = Fixture::new()
        .set("TOSSINVEST_ENABLED", "true")
        .set("TOSSINVEST_CLIENT_ID", "id")
        .set("TOSSINVEST_CLIENT_SECRET", "secret")
        .config();
    assert_eq!(
        config
            .toss_invest
            .map(|toss| toss.client_id.expose().to_owned()),
        Some("id".to_owned())
    );
}

#[test]
fn ai_timeout_syntax_error_is_reported_once() {
    let failures = Fixture::new().set("AI_TIMEOUT", "1").failures();
    assert_eq!(failures, ["load AI_TIMEOUT: invalid duration"]);
}

#[test]
fn idle_connections_per_host_have_no_separate_total() {
    let config = Fixture::new()
        .set("AI_MAX_IDLE_CONNS_PER_HOST", "41")
        .config();
    assert_eq!(config.ai.max_idle_conns_per_host, 41);
}

#[test]
fn ai_timeout_must_be_positive() {
    for value in ["0s", "-1s"] {
        let failures = Fixture::new().set("AI_TIMEOUT", value).failures();
        assert_eq!(failures, ["load AI_TIMEOUT: AI_TIMEOUT must be > 0"]);
    }
    let problems = Fixture::new().set("AI_BREAKER_INTERVAL", "0s").problems();
    assert_contains(
        &problems,
        "AI_BREAKER_INTERVAL must be > 0 when breaker is enabled",
    );
    Fixture::new()
        .set("AI_BREAKER_ENABLED", "false")
        .set("AI_BREAKER_INTERVAL", "0s")
        .config();
}

#[test]
fn model_context_windows_reject_fixed_families() {
    let config = Fixture::new()
        .set(
            "AI_MODEL_CONTEXT_WINDOWS",
            " GPT-4.1=1000000 , custom=32000,custom=64000 ",
        )
        .set("AI_MODEL_CONTEXT_WINDOW_FALLBACK", "128000")
        .config();
    let windows = &config.ai.context_windows;
    assert_eq!(
        (
            windows.get("gpt-4.1"),
            windows.get("custom"),
            config.ai.context_window_fallback
        ),
        (Some(&1_000_000), Some(&64_000), Some(128_000))
    );
    for (key, value, wanted) in [
        (
            "AI_MODEL_CONTEXT_WINDOWS",
            "gpt-5.6-terra=1",
            "gpt-5.6 context window is fixed",
        ),
        (
            "AI_MODEL_CONTEXT_WINDOWS",
            "Claude-x=1",
            "claude context window is fixed",
        ),
        ("AI_MODEL_CONTEXT_WINDOWS", "model", "expected model=window"),
        ("AI_MODEL_CONTEXT_WINDOWS", "=5", "empty model key"),
        ("AI_MODEL_CONTEXT_WINDOWS", "m=0", "window must be positive"),
        (
            "AI_MODEL_CONTEXT_WINDOW_FALLBACK",
            "big",
            "invalid window \"big\": window must be an integer",
        ),
    ] {
        let error = Fixture::new().set(key, value).load().unwrap_err();
        assert_matches!(&error, Error::Load(_), "{error}");
        assert!(
            error.to_string().contains(&format!("load {key}: ")),
            "{error}"
        );
        assert!(error.to_string().contains(wanted), "{error}");
    }
}
