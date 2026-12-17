use std::time::Duration;

use super::{assert_lines, render};
use crate::analytics::Provider;
use crate::analytics::attempt::{Attempt, Ended, Label, Observer as _};
use crate::observability::{MAX_OPERATION_BYTES, MAX_OPERATIONS, Metrics, bounded_operation};

fn attempt(operation: &'static str, ended: Ended, hedge: bool) -> Attempt {
    Attempt {
        label: Label {
            provider: Provider::Anthropic,
            operation,
        },
        number: 1,
        ended,
        hedge,
        status: Some(529),
        headers: Some(Duration::from_millis(900)),
        first_event: None,
        total: Duration::from_secs(1),
    }
}

#[test]
fn attempts_count_by_provider_operation_outcome_and_hedge() {
    let metrics = Metrics::default();
    metrics.observe(&attempt("answer", Ended::HeaderTimeout, true));
    metrics.observe(&attempt("answer", Ended::HeaderTimeout, true));
    metrics.observe(&Attempt {
        first_event: Some(Duration::from_millis(250)),
        ..attempt("answer", Ended::Succeeded, false)
    });
    metrics.observe(&attempt("guard_review", Ended::Canceled, false));
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            "# TYPE chat_bot_llm_attempts_total counter",
            r#"chat_bot_llm_attempts_total{hedge="false",operation="answer",outcome="succeeded",provider="anthropic"} 1"#,
            r#"chat_bot_llm_attempts_total{hedge="true",operation="answer",outcome="header_timeout",provider="anthropic"} 2"#,
            r#"chat_bot_llm_attempts_total{hedge="false",operation="guard_review",outcome="canceled",provider="anthropic"} 1"#,
            "chat_bot_llm_attempts_total_dropped_series_total 0",
            "# TYPE chat_bot_llm_attempt_first_event_seconds histogram",
            r#"chat_bot_llm_attempt_first_event_seconds_bucket{operation="answer",provider="anthropic",le="0.25"} 1"#,
            r#"chat_bot_llm_attempt_first_event_seconds_count{operation="answer",provider="anthropic"} 1"#,
            "chat_bot_llm_attempt_first_event_seconds_dropped_series_total 0",
        ],
    );
    assert!(
        !text
            .contains(r#"chat_bot_llm_attempt_first_event_seconds_count{operation="guard_review""#)
    );
}

#[test]
fn unbounded_operations_and_overflow_are_counted_as_dropped() {
    let metrics = Metrics::default();
    let long: &'static str = Box::leak("a".repeat(MAX_OPERATION_BYTES + 1).into_boxed_str());
    for operation in ["", "Answer", "answer-v2", "ánswer", long] {
        assert!(!bounded_operation(operation), "{operation}");
        metrics.observe(&Attempt {
            first_event: Some(Duration::from_secs(1)),
            ..attempt(operation, Ended::Failed, false)
        });
    }
    let names: Vec<&'static str> = (0..=MAX_OPERATIONS)
        .map(|index| &*Box::leak(format!("op_{index}").into_boxed_str()))
        .collect();
    for name in &names {
        metrics.observe(&attempt(name, Ended::Failed, false));
    }
    metrics.observe(&attempt(names[0], Ended::Failed, false));
    let text = render(&metrics);
    assert_lines(
        &text,
        &[
            r#"chat_bot_llm_attempts_total{hedge="false",operation="op_0",outcome="failed",provider="anthropic"} 2"#,
            "chat_bot_llm_attempts_total_dropped_series_total 6",
            "chat_bot_llm_attempt_first_event_seconds_dropped_series_total 5",
        ],
    );
    let last = format!(r#"operation="op_{MAX_OPERATIONS}""#);
    assert!(!text.contains(&last), "{text}");
    assert!(bounded_operation(&"z".repeat(MAX_OPERATION_BYTES)));
}
