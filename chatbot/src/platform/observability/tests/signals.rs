use std::time::Duration;

use super::{assert_lines, has_line, render};
use crate::ai::TokenUsage;
use crate::mention_digest::{
    AdmissionMetrics, ClaimResult, DeliveryMetrics, PolicyPhase, PolicyScope, RecordResult,
    RepositoryMetrics, Resolution, SendResult,
};
use crate::platform::observability::answermetrics::{
    DeliveryPhase, FirstProgressObservation, FirstProgressOutcome, FirstProgressPhase,
    FirstProgressPhaseObservation, PromiseCorrectionObservation, PromiseCorrectionStatus,
};
use crate::platform::observability::deliverylatency::Observer;
use crate::platform::observability::labels::{
    ArtifactFormat, ArtifactStatus, EscalationStage, FeedDegraded, GroundingStatus, GuardDecision,
    GuardEvaluation, GuardSource, ThreadBindingCode,
};
use crate::platform::observability::llmmetrics::{
    FailureReason, InputTokenPreflight, InputTokenPreflightOutcome, InputTokenPreflightReason,
};
use crate::platform::observability::{DrawCounters, DrawOutcome, Event, Metrics};

#[test]
fn every_event_counter_renders_under_its_metric_name() {
    let metrics = Metrics::default();
    for event in Event::ALL {
        metrics.count(event);
    }
    metrics.count(Event::KakaoFeedEvent);
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            "chat_bot_bot_ask_accepted_total 1",
            "chat_bot_bot_answer_replies_total 1",
            "chat_bot_question_help_cards_throttled_total 1",
            "chat_bot_question_usage_prune_saturated_total 1",
            "chat_bot_iris_webhook_route_rejected_total 1",
            "chat_bot_kakao_feed_event_total 2",
            "chat_bot_command_queue_full_total 1",
        ],
    );
    let counted = text.lines().filter(|line| line.ends_with(" 1")).count();
    assert!(counted >= Event::ALL.len() - 1, "{text}");
}

#[test]
fn draw_counters_snapshot_accepted_and_queue_full() {
    let metrics = Metrics::default();
    metrics.observe_draw(DrawOutcome::Accepted);
    metrics.observe_draw(DrawOutcome::QueueFull);
    metrics.observe_draw(DrawOutcome::QueueFull);
    assert_eq!(
        metrics.draw_counters(),
        DrawCounters {
            accepted: 1,
            queue_full: 2
        }
    );
    assert!(!render(&metrics).contains("draw"));
}

#[test]
fn guard_metrics_expose_only_closed_labels() {
    let metrics = Metrics::default();
    metrics.observe_guard_evaluation(GuardEvaluation {
        source: GuardSource::SessionPatch,
        decision: GuardDecision::Review,
        cache_hit: true,
    });
    metrics.observe_guard_escalation_fail_open(EscalationStage::MutedCheck);
    metrics.observe_guard_escalation_fail_open(EscalationStage::Record);
    metrics.observe_guard_escalation_fail_open(EscalationStage::Record);
    assert_lines(
        &render(&metrics),
        &[
            r#"chat_bot_guard_evaluations_total{cache_hit="true",decision="review",source="session_patch"} 1"#,
            r#"chat_bot_guard_escalation_fail_open_total{stage="muted_check"} 1"#,
            r#"chat_bot_guard_escalation_fail_open_total{stage="record"} 2"#,
            "chat_bot_guard_evaluations_total_dropped_series_total 0",
        ],
    );
    assert_eq!(GuardSource::parse("UNBOUNDED_SOURCE"), None);
    assert_eq!(GuardDecision::parse("UNBOUNDED_DECISION"), None);
    assert_eq!(EscalationStage::parse("UNBOUNDED_STAGE"), None);
}

#[test]
fn kakao_feed_degraded_status_is_an_allow_list() {
    let metrics = Metrics::default();
    assert!(!render(&metrics).contains("chat_bot_kakao_feed_event_degraded_total{"));
    for raw in [
        "unknown",
        "schema_error",
        "schema_error",
        "decode_error",
        "recognized",
        "",
        "garbage",
    ] {
        if let Some(status) = FeedDegraded::parse(raw) {
            metrics.observe_kakao_feed_degraded(status);
        }
    }
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_kakao_feed_event_degraded_total{status="unknown"} 1"#,
            r#"chat_bot_kakao_feed_event_degraded_total{status="schema_error"} 2"#,
            r#"chat_bot_kakao_feed_event_degraded_total{status="decode_error"} 1"#,
        ],
    );
    assert!(!text.contains(r#"status="recognized""#));
}

#[test]
fn thread_binding_codes_fold_only_ascii_case() {
    let metrics = Metrics::default();
    assert!(!render(&metrics).contains("chat_bot_session_thread_binding_failures_total{"));
    for raw in [
        "PTB01",
        "ptb01",
        "ptb02",
        "55P03",
        "",
        "23505",
        "\u{ff50}tb01",
        "ptb01 ",
    ] {
        metrics.observe_session_thread_binding_failure(ThreadBindingCode::classify(raw));
    }
    assert_lines(
        &render(&metrics),
        &[
            r#"chat_bot_session_thread_binding_failures_total{code="ptb01"} 2"#,
            r#"chat_bot_session_thread_binding_failures_total{code="ptb02"} 1"#,
            r#"chat_bot_session_thread_binding_failures_total{code="other"} 5"#,
        ],
    );
}

#[test]
fn web_search_renders_calls_and_all_grounding_series() {
    let metrics = Metrics::default();
    let empty = render(&metrics);
    for status in GroundingStatus::ALL {
        let line = format!(r#"chat_bot_web_search_grounding_total{{status="{status}"}} 0"#);
        assert!(has_line(&empty, &line), "{empty}");
    }
    metrics.observe_web_search_calls(3);
    metrics.observe_web_search_calls(0);
    metrics.observe_web_search_grounding(GroundingStatus::NoSearch);
    assert_lines(
        &render(&metrics),
        &[
            "chat_bot_web_search_tool_calls_total 3",
            r#"chat_bot_web_search_grounding_total{status="no_search"} 1"#,
        ],
    );
}

#[test]
fn promise_correction_counts_terminal_status_and_called_latency() {
    let metrics = Metrics::default();
    metrics.observe_promise_correction(&PromiseCorrectionObservation {
        status: PromiseCorrectionStatus::Success,
        called: true,
        duration: Duration::from_millis(50),
    });
    metrics.observe_promise_correction(&PromiseCorrectionObservation {
        status: PromiseCorrectionStatus::Success,
        called: false,
        duration: Duration::from_secs(9),
    });
    assert_lines(
        &render(&metrics),
        &[
            "chat_bot_answer_promise_correction_calls_total 1",
            r#"chat_bot_answer_promise_correction_terminal_total{status="success"} 2"#,
            "chat_bot_answer_promise_correction_duration_seconds_sum 0.05",
            "chat_bot_answer_promise_correction_duration_seconds_count 1",
        ],
    );
}

#[test]
fn artifact_and_delivery_phase_labels_stay_closed() {
    let metrics = Metrics::default();
    for (format, status) in [
        ("html", "fresh"),
        ("FORMAT_SENTINEL", "fresh"),
        ("html", "STATUS_SENTINEL"),
    ] {
        if let (Some(format), Some(status)) =
            (ArtifactFormat::parse(format), ArtifactStatus::parse(status))
        {
            metrics.observe_artifact_delivery(format, status);
        }
    }
    metrics.observe_answer_post_generation(Duration::from_secs(2));
    metrics.observe_answer_delivery_phase(DeliveryPhase::OutputPrepare, Duration::from_millis(250));
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_answer_artifact_delivery_total{format="html",status="fresh"} 1"#,
            "chat_bot_answer_post_generation_duration_seconds_count 1",
            "chat_bot_answer_post_generation_duration_seconds_sum 2",
            r#"chat_bot_answer_delivery_phase_duration_seconds_count{phase="output_prepare"} 1"#,
            r#"chat_bot_answer_delivery_phase_duration_seconds_sum{phase="output_prepare"} 0.25"#,
        ],
    );
    assert!(!text.contains("SENTINEL"));
}

fn phases(durations: [(FirstProgressPhase, u64); 5]) -> Vec<FirstProgressPhaseObservation> {
    durations
        .into_iter()
        .map(|(phase, millis)| FirstProgressPhaseObservation {
            phase,
            duration: Duration::from_millis(millis),
        })
        .collect()
}

#[test]
fn first_progress_records_durations_only_for_complete_sent_observations() {
    let metrics = Metrics::default();
    let complete = phases([
        (FirstProgressPhase::SourceToAdmission, 100),
        (FirstProgressPhase::InboxWait, 200),
        (FirstProgressPhase::PreGeneration, 300),
        (FirstProgressPhase::TimerWait, 10_000),
        (FirstProgressPhase::IrisConfirmation, 400),
    ]);
    let mut duplicated = complete.clone();
    duplicated[4].phase = FirstProgressPhase::InboxWait;
    for (outcome, phases) in [
        (FirstProgressOutcome::Sent, complete.clone()),
        (FirstProgressOutcome::Sent, complete[..4].to_vec()),
        (FirstProgressOutcome::Sent, duplicated),
        (FirstProgressOutcome::InvalidSourceTime, Vec::new()),
    ] {
        metrics.observe_question_first_progress(&FirstProgressObservation {
            outcome,
            e2e_duration: Duration::from_secs(11),
            phases,
        });
    }
    assert_lines(
        &render(&metrics),
        &[
            r#"chat_bot_question_first_progress_total{outcome="sent"} 1"#,
            r#"chat_bot_question_first_progress_total{outcome="invalid_source_time"} 1"#,
            "chat_bot_question_first_progress_e2e_duration_seconds_count 1",
            "chat_bot_question_first_progress_e2e_duration_seconds_sum 11",
            r#"chat_bot_question_first_progress_e2e_duration_seconds_bucket{le="10.5"} 0"#,
            r#"chat_bot_question_first_progress_e2e_duration_seconds_bucket{le="11"} 1"#,
            r#"chat_bot_question_first_progress_phase_duration_seconds_count{phase="timer_wait"} 1"#,
            r#"chat_bot_question_first_progress_phase_duration_seconds_sum{phase="timer_wait"} 10"#,
        ],
    );
}

#[test]
fn mention_metrics_ignore_empty_counts_and_out_of_range_items() {
    let metrics = Metrics::default();
    metrics.observe_mention_inbox_record(RecordResult::Stored, 2);
    metrics.observe_mention_inbox_record(RecordResult::Skipped, 0);
    AdmissionMetrics::observe_mention_inbox_resolve(&metrics, Resolution::Delivered, 2);
    RepositoryMetrics::observe_mention_inbox_resolve(&metrics, Resolution::PermanentFailure, 1);
    metrics.observe_mention_digest_claim(ClaimResult::Created);
    metrics.observe_mention_digest_send(SendResult::Success);
    AdmissionMetrics::observe_mention_inbox_policy_block(
        &metrics,
        PolicyPhase::Admission,
        PolicyScope::User,
        2,
    );
    for items in [0, 1, 50, 51] {
        metrics.observe_mention_digest_items(items);
    }
    metrics.set_mention_digest_pending(7);
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_mention_inbox_record_total{result="stored"} 2"#,
            r#"chat_bot_mention_inbox_resolve_total{reason="delivered"} 2"#,
            r#"chat_bot_mention_inbox_resolve_total{reason="permanent_failure"} 1"#,
            r#"chat_bot_mention_digest_claim_total{result="created"} 1"#,
            r#"chat_bot_mention_digest_send_total{result="success"} 1"#,
            r#"chat_bot_mention_inbox_policy_block_total{phase="admission",scope="user"} 2"#,
            r#"chat_bot_mention_digest_items_bucket{le="1"} 1"#,
            r#"chat_bot_mention_digest_items_bucket{le="50"} 2"#,
            "chat_bot_mention_digest_items_count 2",
            "chat_bot_mention_digest_pending 7",
        ],
    );
    assert!(!text.contains(r#"result="skipped""#));
}

#[test]
fn llm_generation_records_duration_and_positive_tokens() {
    let metrics = Metrics::default();
    let usage = TokenUsage {
        input: 1000,
        cached_input: 200,
        cache_write: 300,
        ..TokenUsage::default()
    };
    metrics.observe_llm_generation(Duration::from_secs(2), &usage);
    let negative = TokenUsage {
        input: -5,
        cached_input: 0,
        cache_write: -1,
        ..TokenUsage::default()
    };
    metrics.observe_llm_generation(Duration::from_secs(700), &negative);
    assert_lines(
        &render(&metrics),
        &[
            "# TYPE chat_bot_llm_generation_duration_seconds histogram",
            r#"chat_bot_llm_generation_duration_seconds_bucket{le="1"} 0"#,
            r#"chat_bot_llm_generation_duration_seconds_bucket{le="2"} 1"#,
            r#"chat_bot_llm_generation_duration_seconds_bucket{le="600"} 1"#,
            r#"chat_bot_llm_generation_duration_seconds_bucket{le="+Inf"} 2"#,
            "chat_bot_llm_generation_duration_seconds_sum 702",
            "chat_bot_llm_input_tokens_total 1000",
            "chat_bot_llm_cached_input_tokens_total 200",
            "chat_bot_llm_cache_write_tokens_total 300",
        ],
    );
}

#[test]
fn input_token_preflight_seeds_valid_pairs_and_rejects_inconsistent_ones() {
    let metrics = Metrics::default();
    let seeded = render(&metrics)
        .lines()
        .filter(|line| line.starts_with("chat_bot_llm_input_tokens_preflight_total{"))
        .count();
    let valid = InputTokenPreflightOutcome::ALL
        .into_iter()
        .flat_map(|outcome| {
            InputTokenPreflightReason::ALL
                .into_iter()
                .filter_map(move |reason| InputTokenPreflight::new(outcome, reason))
        })
        .count();
    assert_eq!((seeded, valid), (19, 19));
    assert_eq!(
        InputTokenPreflight::new(
            InputTokenPreflightOutcome::Counted,
            InputTokenPreflightReason::InvalidRequest
        ),
        None
    );
    metrics.observe_input_token_preflight(InputTokenPreflight::COUNTED);
    metrics.observe_llm_generation_failure(FailureReason::Provider5xx);
    assert_lines(
        &render(&metrics),
        &[
            r#"chat_bot_llm_input_tokens_preflight_total{outcome="counted",reason="none"} 1"#,
            r#"chat_bot_llm_input_tokens_preflight_total{outcome="skipped",reason="invalid_request"} 0"#,
            r#"chat_bot_llm_generation_failures_total{reason="provider_5xx"} 1"#,
        ],
    );
}
