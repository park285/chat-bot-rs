pub mod answermetrics;
pub mod labels;
pub mod llmmetrics;

mod answer;
mod attempts;
mod counters;
mod emoticon;
mod family;
mod guard;
mod inbox;
mod llm;
mod logging;
mod mention;
mod process;
#[cfg(test)]
mod tests;
mod text;
mod valkeyinfo;
mod webhook;
mod websearch;

use std::time::Duration;

use iris_client::webhook::SignatureVersionDiagnostics;
use workercontract::{Registry, SampleTime};

use self::answermetrics::{FirstProgressObservation, PromiseCorrectionObservation};
use self::family::CounterVec;
use self::labels::{
    ArtifactFormat, ArtifactStatus, EscalationStage, FeedDegraded, GroundingStatus,
    GuardEvaluation, ThreadBindingCode,
};
use self::llmmetrics::{FailureReason, InputTokenPreflight};
use crate::ai::{TokenUsage, attempt};
use crate::bot::mentioninbox::SendResult;
use crate::inbox::Diagnostics;

pub use self::attempts::{MAX_OPERATION_BYTES, MAX_OPERATIONS, bounded_operation};
pub use self::counters::{DrawCounters, DrawOutcome, Event};
pub use self::valkeyinfo::{
    InfoError, MAX_INFO_BYTES, Moment, NodeInfo, OBSERVATION_MAX_AGE, bounded_endpoint, parse_info,
};
pub use self::webhook::WebhookObserver;

pub struct Scrape<'a> {
    pub signatures: SignatureVersionDiagnostics,
    pub inbox: Option<&'a Diagnostics>,
    pub workers: Option<&'a Registry>,
    pub at: Moment,
}

pub struct Metrics {
    webhook: webhook::Webhook,
    counters: counters::Counters,
    guard: guard::Guard,
    web_search: websearch::WebSearch,
    answer: answer::Answer,
    emoticon: emoticon::Emoticon,
    mention: mention::Mention,
    kakao_feed: CounterVec<(FeedDegraded,)>,
    thread_binding: CounterVec<(ThreadBindingCode,)>,
    llm: llm::Llm,
    attempts: attempts::Attempts,
    valkey: valkeyinfo::ValkeyState,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            webhook: webhook::Webhook::default(),
            counters: counters::Counters::default(),
            guard: guard::Guard::default(),
            web_search: websearch::WebSearch::default(),
            answer: answer::Answer::default(),
            emoticon: emoticon::Emoticon::default(),
            mention: mention::Mention::default(),
            kakao_feed: CounterVec::new(
                "chat_bot_kakao_feed_event_degraded_total",
                "Degraded kakao_feed typed events by bounded status (unknown, schema_error, decode_error).",
            ),
            thread_binding: CounterVec::new(
                "chat_bot_session_thread_binding_failures_total",
                "Session thread binding failures treated as terminal, by bounded failure code (ptb01, ptb02, other).",
            ),
            llm: llm::Llm::default(),
            attempts: attempts::Attempts::default(),
            valkey: valkeyinfo::ValkeyState::default(),
        }
    }
}

impl Metrics {
    pub fn count(&self, event: Event) {
        self.counters.count(event);
    }

    pub fn observe_draw(&self, outcome: DrawOutcome) {
        self.counters.draw(outcome);
    }

    pub fn draw_counters(&self) -> DrawCounters {
        self.counters.draw_counters()
    }

    pub fn observe_guard_evaluation(&self, evaluation: GuardEvaluation) {
        self.guard.evaluation(evaluation);
    }

    pub fn observe_guard_escalation_fail_open(&self, stage: EscalationStage) {
        self.guard.escalation_fail_open(stage);
    }

    pub fn observe_web_search_calls(&self, calls: u64) {
        self.web_search.calls(calls);
    }

    pub fn observe_web_search_grounding(&self, status: GroundingStatus) {
        self.web_search.grounding(status);
    }

    pub fn observe_promise_correction(&self, observation: &PromiseCorrectionObservation) {
        self.answer.promise_correction(observation);
    }

    pub fn observe_question_first_progress(&self, observation: &FirstProgressObservation) {
        self.answer.first_progress(observation);
    }

    pub fn observe_artifact_delivery(&self, format: ArtifactFormat, status: ArtifactStatus) {
        self.answer.artifact(format, status);
    }

    pub fn observe_mention_digest_send(&self, result: SendResult) {
        self.mention.send(result);
    }

    pub fn observe_mention_digest_items(&self, count: usize) {
        self.mention.items(count);
    }

    pub fn observe_kakao_feed_degraded(&self, status: FeedDegraded) {
        self.kakao_feed.add((status,), 1);
    }

    pub fn observe_session_thread_binding_failure(&self, code: ThreadBindingCode) {
        self.thread_binding.add((code,), 1);
    }

    pub fn observe_llm_generation(&self, duration: Duration, usage: &TokenUsage) {
        self.llm.generation.observe(duration.as_secs_f64());
        self.counters.add_tokens(usage);
    }

    pub fn observe_llm_generation_failure(&self, reason: FailureReason) {
        self.llm.failure(reason);
    }

    pub fn observe_input_token_preflight(&self, preflight: InputTokenPreflight) {
        self.llm.preflight(preflight);
    }

    pub fn observe_valkey_info(
        &self,
        info: &str,
        endpoint: &str,
        at: Moment,
    ) -> Result<(), InfoError> {
        self.valkey.observe(info, endpoint, at)
    }

    pub fn observe_valkey_unavailable(&self) {
        self.valkey.unavailable();
    }

    pub async fn render_async(&self, scrape: &Scrape<'_>) -> Vec<u8> {
        let process = process::collect().await;
        self.render_with_process(scrape, process)
    }

    pub fn render(&self, scrape: &Scrape<'_>) -> Vec<u8> {
        self.render_with_process(scrape, process::sample())
    }

    fn render_with_process(&self, scrape: &Scrape<'_>, process: process::Snapshot) -> Vec<u8> {
        let mut out = String::with_capacity(48 * 1024);
        self.webhook.write(&mut out);
        self.counters.write(&mut out, scrape.signatures);
        self.guard.write(&mut out);
        self.web_search.write(&mut out);
        self.answer.write(&mut out);
        self.emoticon.write(&mut out);
        self.mention.write(&mut out);
        self.kakao_feed.write(&mut out);
        self.thread_binding.write(&mut out);
        self.llm.write(&mut out);
        self.attempts.write(&mut out);
        if let Some(diagnostics) = scrape.inbox {
            inbox::write(&mut out, diagnostics);
        }
        self.valkey.write(&mut out, scrape.at);
        if let Some(registry) = scrape.workers {
            registry
                .write_prometheus(
                    &mut out,
                    SampleTime::new(scrape.at.wall, scrape.at.monotonic),
                )
                .expect("writing to a String cannot fail");
        }
        logging::write(&mut out);
        process::write(&mut out, process);
        out.into_bytes()
    }
}

impl attempt::Observer for Metrics {
    fn observe(&self, attempt: &attempt::Attempt) {
        self.attempts.observe(attempt);
    }
}
