use std::sync::Arc;

use chatbot_provider::openaicompat::{Client, OPENAI_BASE_URL, Settings};

use super::smoke;

#[tokio::test]
#[ignore = "billed OpenAI Responses call; set RUN_OPENAI_LIVE_SMOKE=true"]
async fn openai_responses_live_smoke() {
    if !smoke::enabled("RUN_OPENAI_LIVE_SMOKE") {
        eprintln!("set RUN_OPENAI_LIVE_SMOKE=true to run billed OpenAI Responses live smoke");
        return;
    }
    let api_key = smoke::secret("OPENAI_API_KEY").expect("OPENAI_API_KEY");
    let model = smoke::required("CHAT_MODEL")
        .expect("OPENAI_API_KEY (or OPENAI_API_KEY_FILE) and CHAT_MODEL are required");
    assert!(
        !api_key.is_empty(),
        "OPENAI_API_KEY (or OPENAI_API_KEY_FILE) and CHAT_MODEL are required"
    );
    let effort = std::env::var("CHAT_REASONING_EFFORT").unwrap_or_default();
    let settings = Settings {
        base_url: OPENAI_BASE_URL,
        api_key: &api_key,
        model: &model,
        reasoning_effort: &effort,
        policy: smoke::policy(),
        breaker: None,
    };
    let client = Client::new(&settings, smoke::http(), None).expect("OpenAI client");
    let options = smoke::Options {
        label: "OPENAI_LIVE",
        model,
        require_cache_read: false,
        count_overhead_tokens: 0,
        video: None,
        long_video: None,
    };
    smoke::run(Arc::new(client), &options).await;
}
