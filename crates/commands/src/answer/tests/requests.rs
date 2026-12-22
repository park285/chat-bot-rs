use std::sync::Arc;

use chatbot_features::types::MessageContext;
use chatbot_observability::Metrics;
use chatbot_provider::ai::CompletionResult;
use chatbot_provider::websearch::Grounding;

use super::grounding::{FakeGrounder, Script};
use super::pipeline::ask;
use super::support::{FakeGenerator, FakeMemory, FakeRuntime, locked, parts, settings};
use crate::answer::Controller;

#[tokio::test]
async fn grounded_answer_pipeline_sends_reply_with_web_grounding() {
    let generator = Arc::new(FakeGenerator::answering(vec![Ok(CompletionResult {
        text: r#"{"response_mode":"answer","answer_body":"최신 정보입니다."}"#.to_owned(),
        ..CompletionResult::default()
    })]));
    let metrics = Arc::new(Metrics::default());
    let grounder = FakeGrounder::new(Script::Found(Grounding {
        brief: "최근 요약".to_owned(),
        sources: Vec::new(),
        search_requests: 1,
    }));
    let mut configured = parts(&generator, Arc::new(FakeMemory::default()), &metrics);
    configured.grounder = Some(grounder);
    let controller =
        Controller::new(configured, settings(), FakeRuntime::default()).expect("controller");
    let context = MessageContext {
        room_id: "room-1".to_owned(),
        user_id: "user-1".to_owned(),
        ..MessageContext::default()
    };
    controller.ask(ask(&context, "오늘 뉴스 알려줘")).await;
    assert_eq!(locked(&generator.requests).len(), 1);
    assert_eq!(locked(&controller.runtime().state).sent.len(), 1);
}
