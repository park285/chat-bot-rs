use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use iris_client::webhook::{Metrics as _, SignatureVersionDiagnostics};

use super::assert_lines;
use crate::ai::TokenUsage;
use crate::ai::attempt::{Attempt, Ended, Label, Observer as _};
use crate::bot::emoticon::{CachePath, Eviction, LoadOutcome, Lookup, Observer as _};
use crate::inbox::{Diagnostics, TransitionLabel};
use crate::mention_digest::{
    AdmissionMetrics, ClaimResult, DeliveryMetrics, PolicyPhase, PolicyScope, RecordResult,
    RepositoryMetrics, Resolution, SendResult,
};
use crate::platform::analytics::Provider;
use crate::platform::observability::answermetrics::{
    DeliveryPhase, FirstProgressObservation, FirstProgressOutcome, FirstProgressPhase,
    FirstProgressPhaseObservation, PromiseCorrectionObservation, PromiseCorrectionStatus,
};
use crate::platform::observability::deliverylatency::Observer as _;
use crate::platform::observability::labels::{
    ArtifactFormat, ArtifactStatus, EscalationStage, FeedDegraded, GroundingStatus, GuardDecision,
    GuardEvaluation, GuardSource, ThreadBindingCode,
};
use crate::platform::observability::llmmetrics::{FailureReason, InputTokenPreflight};
use crate::platform::observability::{Event, Metrics, Moment, Scrape, WebhookObserver};
use crate::storage::webhook_inbox::DeadReason;

const EPOCH_SECONDS: u64 = 1_700_000_000;
const VALKEY_INFO: &str = "# Memory\r\nused_memory:1024\r\nused_memory_rss:2048\r\nmaxmemory:4096\r\nmaxmemory_policy:allkeys-lru\r\n# Stats\r\nevicted_keys:3\r\n# Persistence\r\naof_enabled:1\r\n# Errorstats\r\nerrorstat_OOM:count=2\r\n";

fn sample_moment(offset: Duration) -> Moment {
    Moment {
        wall: UNIX_EPOCH + Duration::from_secs(EPOCH_SECONDS) + offset,
        monotonic: Instant::now() + offset,
    }
}

fn populated_metrics(at: Moment) -> Arc<Metrics> {
    let metrics = Arc::new(Metrics::default());
    observe_webhook_and_events(&metrics);
    observe_answer_and_guards(&metrics);
    observe_mentions_and_emoticon(&metrics);
    observe_llm_and_valkey(&metrics, at);
    metrics
}

fn observe_webhook_and_events(metrics: &Arc<Metrics>) {
    let observer = WebhookObserver(Arc::clone(metrics));
    observer.observe_request();
    observer.observe_unauthorized();
    observer.observe_bad_request();
    observer.observe_duplicate();
    observer.observe_enqueue_failure();
    observer.observe_accepted();
    observer.observe_handler_duration(Duration::from_millis(25));
    observer.observe_decode_latency(Duration::from_millis(5));
    for event in Event::ALL {
        metrics.count(event);
    }
    metrics.observe_kakao_feed_degraded(FeedDegraded::SchemaError);
    metrics.observe_session_thread_binding_failure(ThreadBindingCode::Ptb01);
}

fn observe_answer_and_guards(metrics: &Metrics) {
    metrics.observe_guard_evaluation(GuardEvaluation {
        source: GuardSource::UserPrompt,
        decision: GuardDecision::Block,
        cache_hit: false,
    });
    metrics.observe_guard_escalation_fail_open(EscalationStage::Record);
    metrics.observe_web_search_calls(2);
    metrics.observe_web_search_grounding(GroundingStatus::Succeeded);
    metrics.observe_promise_correction(&PromiseCorrectionObservation {
        status: PromiseCorrectionStatus::Success,
        called: true,
        duration: Duration::from_millis(120),
    });
    metrics.observe_question_first_progress(&FirstProgressObservation {
        outcome: FirstProgressOutcome::Sent,
        e2e_duration: Duration::from_secs(2),
        phases: vec![
            FirstProgressPhaseObservation {
                phase: FirstProgressPhase::SourceToAdmission,
                duration: Duration::from_millis(100),
            },
            FirstProgressPhaseObservation {
                phase: FirstProgressPhase::InboxWait,
                duration: Duration::from_millis(200),
            },
            FirstProgressPhaseObservation {
                phase: FirstProgressPhase::PreGeneration,
                duration: Duration::from_millis(300),
            },
            FirstProgressPhaseObservation {
                phase: FirstProgressPhase::TimerWait,
                duration: Duration::from_millis(1000),
            },
            FirstProgressPhaseObservation {
                phase: FirstProgressPhase::IrisConfirmation,
                duration: Duration::from_millis(400),
            },
        ],
    });
    metrics.observe_artifact_delivery(ArtifactFormat::Html, ArtifactStatus::Fresh);
    metrics.observe_answer_post_generation(Duration::from_millis(500));
    metrics.observe_answer_delivery_phase(DeliveryPhase::OutputPrepare, Duration::from_millis(50));
}

fn observe_mentions_and_emoticon(metrics: &Metrics) {
    metrics.observe_emoticon_lookup(CachePath::Request, Lookup::Hit);
    metrics.observe_emoticon_eviction(Eviction::Bytes);
    metrics.observe_emoticon_cache_state(4, 4096);
    metrics.observe_emoticon_load(
        CachePath::Request,
        LoadOutcome::Loaded,
        Duration::from_millis(2),
    );
    metrics.observe_mention_inbox_record(RecordResult::Stored, 1);
    AdmissionMetrics::observe_mention_inbox_resolve(metrics, Resolution::Delivered, 1);
    RepositoryMetrics::observe_mention_inbox_resolve(metrics, Resolution::PermanentFailure, 1);
    metrics.observe_mention_digest_claim(ClaimResult::Created);
    metrics.observe_mention_digest_send(SendResult::Success);
    DeliveryMetrics::observe_mention_inbox_policy_block(
        metrics,
        PolicyPhase::Delivery,
        PolicyScope::Room,
        1,
    );
    metrics.observe_mention_digest_items(3);
    metrics.set_mention_digest_pending(2);
}

fn observe_llm_and_valkey(metrics: &Metrics, at: Moment) {
    metrics.observe_llm_generation(
        Duration::from_secs(1),
        &TokenUsage {
            input: 100,
            cached_input: 20,
            cache_write: 10,
            ..TokenUsage::default()
        },
    );
    metrics.observe_llm_generation_failure(FailureReason::Provider5xx);
    metrics.observe_input_token_preflight(InputTokenPreflight::COUNTED);
    metrics.observe(&Attempt {
        label: Label {
            provider: Provider::Vertex,
            operation: "answer",
        },
        number: 1,
        ended: Ended::Succeeded,
        hedge: false,
        status: Some(200),
        headers: Some(Duration::from_millis(80)),
        first_event: Some(Duration::from_millis(250)),
        total: Duration::from_secs(1),
    });
    metrics
        .observe_valkey_info(VALKEY_INFO, "127.0.0.1:6379", at)
        .expect("valid valkey info");
}

fn sample_diagnostics() -> Diagnostics {
    Diagnostics {
        transitions: std::array::from_fn(|index| (TransitionLabel::ALL[index], 1)),
        dead_reasons: [
            (DeadReason::Permanent, 1),
            (DeadReason::MaxAttempts, 2),
            (DeadReason::DecodeFailure, 0),
            (DeadReason::OutcomeUnknown, 1),
        ],
        dead_rows: 4,
        unresolved_dead_rows: 3,
        oldest_retry_age: Duration::from_secs(5),
        oldest_dead_age: Duration::from_secs(12),
        local_buffered_depth: 1,
        oldest_local_buffered_age: Duration::from_millis(250),
    }
}

const EXPECTED_FAMILIES: &[&str] = &[
    "chat_bot_webhook_requests_total",
    "chat_bot_webhook_handler_duration_seconds",
    "chat_bot_webhook_decode_latency_seconds",
    "chat_bot_bot_generation_failures_total",
    "chat_bot_webhook_signature_v3_validated_total",
    "chat_bot_guard_evaluations_total",
    "chat_bot_web_search_grounding_total",
    "chat_bot_answer_promise_correction_calls_total",
    "chat_bot_question_first_progress_total",
    "chat_bot_answer_artifact_delivery_total",
    "chat_bot_emoticon_cache_requests_total",
    "chat_bot_mention_inbox_record_total",
    "chat_bot_kakao_feed_event_degraded_total",
    "chat_bot_session_thread_binding_failures_total",
    "chat_bot_llm_generation_duration_seconds",
    "chat_bot_llm_attempts_total",
    "chat_bot_llm_attempt_first_event_seconds",
    "chat_bot_worker_inbox_dead_total",
    "chat_bot_valkey_node_info",
    "iris_stack_logging_stdout_dropped_total",
    "process_resident_memory_bytes",
    "process_cpu_seconds_total",
];

const EXPECTED_LINES: &[&str] = &[
    "# HELP chat_bot_bot_generation_failures_total Total number of generation failures returned by the LLM provider.",
    "# HELP chat_bot_session_thread_binding_failures_total Session thread binding failures treated as terminal, by bounded failure code (ptb01, ptb02, other).",
    "chat_bot_webhook_signature_v3_validated_total 7",
    "chat_bot_webhook_signature_unknown_rejected_total 2",
    "chat_bot_webhook_signature_malformed_rejected_total 1",
    r#"chat_bot_llm_attempts_total{hedge="false",operation="answer",outcome="succeeded",provider="vertex"} 1"#,
    r#"chat_bot_llm_attempt_first_event_seconds_count{operation="answer",provider="vertex"} 1"#,
    "chat_bot_worker_inbox_dead_rows 4",
    "chat_bot_worker_inbox_unresolved_dead_rows 3",
    "chat_bot_worker_inbox_oldest_retry_age_seconds 5",
    "chat_bot_worker_inbox_oldest_dead_age_seconds 12",
    "chat_bot_worker_inbox_local_buffer_depth 1",
    "chat_bot_worker_inbox_local_buffer_oldest_age_seconds 0.25",
    "chat_bot_valkey_memory_used_bytes 1024",
    "chat_bot_valkey_memory_limit_bytes 4096",
];

#[test]
fn full_exposition_includes_all_rust_metric_families_without_exclusions() {
    let at = sample_moment(Duration::ZERO);
    let metrics = populated_metrics(at);
    let inbox = sample_diagnostics();
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics {
            v3_validated: 7,
            unknown_rejected: 2,
            malformed_rejected: 1,
        },
        inbox: Some(&inbox),
        workers: None,
        at,
    };
    let rendered = String::from_utf8(metrics.render(&scrape)).expect("UTF-8");
    let families: BTreeSet<&str> = rendered
        .lines()
        .filter_map(|line| line.strip_prefix("# TYPE "))
        .map(|rest| rest.split(' ').next().expect("metric name"))
        .collect();
    for expected in EXPECTED_FAMILIES {
        assert!(families.contains(expected), "missing family {expected}");
    }
    assert_lines(&rendered, EXPECTED_LINES);
    assert!(!rendered.contains("SQLSTATE"));
    assert!(!rendered.contains("returned by OpenAI"));
}
