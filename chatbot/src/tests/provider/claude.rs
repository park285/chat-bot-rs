use std::sync::Arc;

use chatbot_provider::claude::{Client, Settings};

use crate::tests::provider::smoke;

#[tokio::test]
#[ignore = "billed Anthropic call; set RUN_CLAUDE_LIVE_SMOKE=true"]
async fn claude_live_smoke() {
    if !smoke::enabled("RUN_CLAUDE_LIVE_SMOKE") {
        eprintln!("set RUN_CLAUDE_LIVE_SMOKE=true to run billed Claude live smoke");
        return;
    }
    let api_key = smoke::secret("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY");
    let model = smoke::required("CHAT_MODEL")
        .expect("ANTHROPIC_API_KEY (or ANTHROPIC_API_KEY_FILE) and CHAT_MODEL are required");
    assert!(
        !api_key.is_empty(),
        "ANTHROPIC_API_KEY (or ANTHROPIC_API_KEY_FILE) and CHAT_MODEL are required"
    );
    let workspace_id = std::env::var("ANTHROPIC_WORKSPACE_ID").unwrap_or_default();
    let effort = std::env::var("ANTHROPIC_EFFORT").unwrap_or_default();
    let settings = Settings {
        base_url: "",
        api_key: &api_key,
        workspace_id: &workspace_id,
        model: &model,
        effort: &effort,
    };
    let client = Client::new(settings, smoke::http(), smoke::policy()).expect("Claude client");
    let options = smoke::Options {
        label: "CLAUDE_LIVE",
        model,
        require_cache_read: true,
        count_overhead_tokens: 0,
        video: None,
        long_video: None,
    };
    smoke::run(Arc::new(client), &options).await;
}
