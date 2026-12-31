use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::Metrics;
use chatbot_provider::ai::{CompletionResult, Generation, Generator};
use chatbot_state::testsupport::{TempState, guard};
use iris_client::RecentMessage;
use tokio::time::Instant;

use super::*;
use crate::chatstats::summary::prompt::{PromptMessage, SourceMessage};
use crate::chatstats::summary::{JobLimits, Summarizer};
use crate::chatstats::tests::support::{
    FakeGenerator, JOB_TIMEOUT, MAX_QUEUE_AGE, SYSTEM_PROMPT, message, prompts,
};
use crate::chatstats::{Scope, SummaryCursors};

struct AdvancingGenerator(Duration);

impl Generator for AdvancingGenerator {
    fn generate<'a>(
        &'a self,
        _request: &'a CompletionRequest,
        _deadline: Instant,
        _operation: Option<&'a str>,
    ) -> Generation<'a> {
        let step = self.0;
        Box::pin(async move {
            tokio::time::advance(step).await;
            Ok(CompletionResult {
                text: "요약 결과입니다.".to_owned(),
                ..CompletionResult::default()
            })
        })
    }
}

async fn summarizer_with(generator: Arc<dyn Generator>) -> (TempState, Summarizer) {
    let state = TempState::open().await;
    let summarizer = Summarizer {
        generator,
        guard: guard(true, None),
        prompts: prompts(SYSTEM_PROMPT),
        metrics: Arc::new(Metrics::default()),
        cursors: SummaryCursors::new(Arc::clone(&state.db)),
        model: "gpt-test".to_owned(),
        limits: JobLimits::new(JOB_TIMEOUT, MAX_QUEUE_AGE).expect("positive limits"),
    };
    (state, summarizer)
}

fn one_candidate() -> Vec<Candidate> {
    let raw: RecentMessage = message(1, 7, "hello", 100);
    let source = SourceMessage::from_recent(&raw, "alice");
    let entry = PromptMessage::from_source(&source);
    vec![Candidate { source, entry }]
}

#[tokio::test]
async fn summarize_returns_deadline_when_protection_budget_is_expired() {
    let (_state, summarizer) = summarizer_with(Arc::new(FakeGenerator::default())).await;
    let scope = Scope::new("1", "", "");
    let expired = Instant::now() - Duration::from_secs(1);
    let deadlines = Deadlines {
        generation: expired,
        finish: expired + Duration::from_secs(30),
    };
    let result = summarizer.prepare(&scope, one_candidate(), deadlines).await;
    assert!(matches!(result, Err(SummaryError::Deadline)));
}

#[tokio::test(start_paused = true)]
async fn summarize_validates_within_finish_reserve_after_generation_budget_expires() {
    let (_state, summarizer) =
        summarizer_with(Arc::new(AdvancingGenerator(Duration::from_secs(15)))).await;
    let scope = Scope::new("1", "", "");
    let started = Instant::now();
    let deadlines = Deadlines {
        generation: started + Duration::from_secs(10),
        finish: started + Duration::from_secs(40),
    };
    let prepared = summarizer
        .prepare(&scope, one_candidate(), deadlines)
        .await
        .expect("prepare");
    let summary = summarizer
        .summarize(prepared, deadlines)
        .await
        .expect("finish reserve allows post-generation validation");
    assert_eq!(summary.generated, "요약 결과입니다.");
    assert_eq!(summary.messages, 1);
}

#[tokio::test(start_paused = true)]
async fn summarize_returns_deadline_when_finish_budget_is_expired() {
    let (_state, summarizer) =
        summarizer_with(Arc::new(AdvancingGenerator(Duration::from_secs(45)))).await;
    let scope = Scope::new("1", "", "");
    let started = Instant::now();
    let deadlines = Deadlines {
        generation: started + Duration::from_secs(10),
        finish: started + Duration::from_secs(40),
    };
    let prepared = summarizer
        .prepare(&scope, one_candidate(), deadlines)
        .await
        .expect("prepare");
    let result = summarizer.summarize(prepared, deadlines).await;
    assert!(matches!(result, Err(SummaryError::Deadline)));
}
