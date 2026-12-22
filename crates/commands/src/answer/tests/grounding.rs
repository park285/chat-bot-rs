use std::sync::{Arc, Mutex};

use chatbot_provider::ai::{Citation, Role};
use chatbot_provider::websearch::{Grounder, Grounding, GroundingError, GroundingFuture};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::answer::engine::grounding::{
    GROUNDING_FAILED, GROUNDING_NO_SEARCH, GROUNDING_SUCCEEDED,
};

use super::pipeline::ask;
use super::support::{
    Build, FakeGenerator, Harness, QUESTION, answer, context, locked, message, metric_line,
};

pub enum Script {
    Found(Grounding),
    Failed,
    Hang,
}

pub type Query = (String, Instant);

pub struct FakeGrounder {
    pub script: Mutex<Option<Script>>,
    pub queries: Mutex<Vec<Query>>,
    pub started: Notify,
}

impl FakeGrounder {
    pub fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(Some(script)),
            queries: Mutex::new(Vec::new()),
            started: Notify::new(),
        })
    }
}

impl Grounder for FakeGrounder {
    fn ground<'a>(&'a self, query: &'a str, deadline: Instant) -> GroundingFuture<'a> {
        Box::pin(async move {
            locked(&self.queries).push((query.to_owned(), deadline));
            self.started.notify_one();
            let script = locked(&self.script).take();
            match script {
                Some(Script::Found(grounding)) => Ok(grounding),
                Some(Script::Failed) => Err(GroundingError {
                    source: "search backend failed".into(),
                }),
                Some(Script::Hang) | None => std::future::pending().await,
            }
        })
    }
}

pub fn evidence() -> Grounding {
    Grounding {
        brief: "서울은 맑고 최고 기온은 24도입니다.".to_owned(),
        sources: vec![Citation {
            title: "기상 뉴스".to_owned(),
            url: "https://news.example.org/weather".to_owned(),
        }],
        search_requests: 2,
    }
}

pub fn grounded(generator: FakeGenerator, grounder: &Arc<FakeGrounder>) -> Harness {
    Build {
        generator,
        grounder: Some(Arc::clone(grounder) as Arc<dyn Grounder>),
        ..Build::default()
    }
    .harness()
}

fn developer_positions(harness: &Harness, text: &str) -> Vec<usize> {
    let request = &harness.generator.requests()[0];
    request
        .messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.role == Role::Developer && message.content == text)
        .map(|(index, _)| index)
        .collect()
}

fn grounding_metric(harness: &Harness, status: &str) -> bool {
    let prefix = format!("chat_bot_web_search_grounding_total{{status=\"{status}\"}}");
    metric_line(&harness.metrics, &prefix).is_some_and(|line| line.ends_with(" 1"))
}

#[tokio::test]
async fn grounding_inserts_context_before_final_user() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let harness = grounded(FakeGenerator::default(), &grounder);
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let request = &harness.generator.requests()[0];
    let last = request.messages.len() - 1;
    assert_eq!(request.messages[last].role, Role::User);
    assert_eq!(request.messages[last - 2].role, Role::User);
    assert!(request.messages[last - 2].content.contains("서울은 맑고"));
    assert!(
        request.messages[last - 1]
            .content
            .contains("https://news.example.org/weather")
    );
    assert_eq!(developer_positions(&harness, GROUNDING_SUCCEEDED).len(), 1);
    assert!(grounding_metric(&harness, "succeeded"));
    assert_eq!(locked(&grounder.queries)[0].0, QUESTION);
}

#[tokio::test]
async fn grounding_overlay_fills_missing_search_metadata() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let harness = grounded(
        FakeGenerator::answering(vec![Ok(answer("맑습니다."))]),
        &grounder,
    );
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let stored = harness.controller.runtime().stored().expect("staged");
    assert!(
        stored.reply.reply_text.ends_with("출처: 기상 뉴스"),
        "{}",
        stored.reply.reply_text
    );
}

#[tokio::test]
async fn grounding_failure_continues_ungrounded() {
    let grounder = FakeGrounder::new(Script::Failed);
    let harness = grounded(FakeGenerator::default(), &grounder);
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    assert_eq!(developer_positions(&harness, GROUNDING_FAILED).len(), 1);
    assert!(grounding_metric(&harness, "failed"));
    assert_eq!(
        metric_line(&harness.metrics, "chat_bot_web_search_tool_calls_total"),
        Some("chat_bot_web_search_tool_calls_total 0".to_owned())
    );
    assert_eq!(locked(&harness.memory.state).appended.len(), 1);
}

#[tokio::test]
async fn grounding_keeps_no_search_and_empty_evidence_distinct() {
    let no_search = Grounding {
        search_requests: 0,
        ..evidence()
    };
    let empty = Grounding {
        brief: "  ".to_owned(),
        ..evidence()
    };
    for (grounding, text, status) in [
        (no_search, GROUNDING_NO_SEARCH, "no_search"),
        (empty, GROUNDING_FAILED, "failed"),
    ] {
        let grounder = FakeGrounder::new(Script::Found(grounding));
        let harness = grounded(FakeGenerator::default(), &grounder);
        let context = context();
        harness.controller.ask(ask(&context, QUESTION)).await;
        assert_eq!(developer_positions(&harness, text).len(), 1, "{status}");
        assert!(grounding_metric(&harness, status), "{status}");
    }
}

#[tokio::test]
async fn without_grounder_request_is_unchanged() {
    let harness = Build::default().harness();
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    for text in [GROUNDING_SUCCEEDED, GROUNDING_FAILED, GROUNDING_NO_SEARCH] {
        assert_eq!(developer_positions(&harness, text), Vec::<usize>::new());
    }
}

#[tokio::test]
async fn hanging_grounder_is_bounded_by_grounding_timeout() {
    let grounder = FakeGrounder::new(Script::Hang);
    let mut settings = super::support::settings();
    settings.grounding_timeout = std::time::Duration::from_millis(50);
    let harness = Build {
        grounder: Some(Arc::clone(&grounder) as Arc<dyn Grounder>),
        settings,
        ..Build::default()
    }
    .harness();
    let context = context();
    let started = Instant::now();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let deadline = locked(&grounder.queries)[0].1;
    assert!(deadline <= started + std::time::Duration::from_secs(1));
    assert_eq!(developer_positions(&harness, GROUNDING_FAILED).len(), 1);
    assert_eq!(locked(&harness.memory.state).appended.len(), 1);
}

#[tokio::test]
async fn grounding_context_stays_pinned_through_compaction() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let generator = FakeGenerator::default().counting(vec![Ok(5000), Ok(100)]);
    let harness = grounded(generator, &grounder);
    locked(&harness.memory.state).compact_script = [true, false].into();
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let counted = harness.generator.counted();
    assert_eq!(counted.len(), 2);
    assert_eq!(counted.last(), harness.generator.requests().first());
    for request in counted.iter().chain(harness.generator.requests().iter()) {
        assert!(
            request
                .messages
                .iter()
                .any(|message| message.content == GROUNDING_SUCCEEDED)
        );
    }
    assert_eq!(locked(&grounder.queries).len(), 1);
}

#[tokio::test]
async fn instructions_that_cannot_be_protected_block_before_grounding() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let harness = Build {
        grounder: Some(Arc::clone(&grounder) as Arc<dyn Grounder>),
        skill: "short",
        ..Build::default()
    }
    .harness();
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.answer_blocked")]
    );
    assert_eq!(locked(&grounder.queries).len(), 0);
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(harness.controller.runtime().events(), ["load"]);
}

#[tokio::test]
async fn answer_quoting_its_grounding_evidence_is_delivered() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let quoted = evidence().brief;
    let generator = FakeGenerator::answering(vec![Ok(answer(&quoted))]);
    let harness = grounded(generator, &grounder);
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let runtime = harness.controller.runtime();
    assert_eq!(runtime.replies(), Vec::<String>::new());
    let stored = runtime.stored().expect("staged answer");
    assert!(
        stored.reply.reply_text.contains(&quoted),
        "{}",
        stored.reply.reply_text
    );
}

#[tokio::test]
async fn output_repeating_the_grounding_instruction_is_blocked() {
    let grounder = FakeGrounder::new(Script::Found(evidence()));
    let generator = FakeGenerator::answering(vec![Ok(answer(GROUNDING_SUCCEEDED))]);
    let harness = grounded(generator, &grounder);
    let context = context();
    harness.controller.ask(ask(&context, QUESTION)).await;
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.answer_blocked")]
    );
}
