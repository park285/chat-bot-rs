use crate::runtime::tests::clients::{build, fixture, load};
use chatbot_observability::Metrics;
use std::sync::Arc;

#[tokio::test]
async fn openai_creator_accepts_an_unused_gemini_thinking_level() {
    let mut ignored = fixture();
    ignored
        .set("IMAGE_PROVIDER", "openai")
        .set("IMAGE_GENERATION_THINKING_LEVEL", "low");
    let mut config = load(&ignored);
    let metrics = Arc::new(Metrics::default());
    let clients = build(&config, &metrics).await.expect("assemble clients");
    assert!(super::creator(&config, &clients).expect("openai").is_some());
    config.workers.draw.enabled = false;
    assert!(
        super::creator(&config, &clients)
            .expect("disabled")
            .is_none()
    );
}
