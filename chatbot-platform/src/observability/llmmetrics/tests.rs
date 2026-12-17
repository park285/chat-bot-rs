use super::{
    FailureReason, InputTokenPreflight, InputTokenPreflightOutcome, InputTokenPreflightReason,
};

#[test]
fn failure_reason_labels_keep_the_metric_contract() {
    let labels: Vec<_> = FailureReason::ALL
        .into_iter()
        .map(FailureReason::as_str)
        .collect();
    assert_eq!(
        labels,
        [
            "insufficient_generation_budget",
            "deadline_exceeded",
            "canceled",
            "rate_limited",
            "provider_4xx",
            "provider_5xx",
            "transport_error",
            "generator_error"
        ]
    );
}

#[test]
fn input_token_reasons_keep_registration_order() {
    let labels: Vec<_> = InputTokenPreflightReason::ALL
        .into_iter()
        .map(|reason| reason.to_string())
        .collect();
    assert_eq!(
        labels,
        [
            "none",
            "invalid_request",
            "not_found",
            "provider_4xx",
            "provider_5xx",
            "rate_limited",
            "unsupported",
            "deadline_exceeded",
            "canceled",
            "unknown"
        ]
    );
    let outcomes: Vec<_> = InputTokenPreflightOutcome::ALL
        .into_iter()
        .map(InputTokenPreflightOutcome::as_str)
        .collect();
    assert_eq!(outcomes, ["counted", "skipped", "failed"]);
}

fn valid_pairs() -> Vec<String> {
    InputTokenPreflightOutcome::ALL
        .into_iter()
        .flat_map(|outcome| {
            InputTokenPreflightReason::ALL
                .into_iter()
                .filter_map(move |reason| InputTokenPreflight::new(outcome, reason))
        })
        .map(|pair| format!("{}:{}", pair.outcome(), pair.reason()))
        .collect()
}

#[test]
fn counted_pairs_only_with_none_and_other_outcomes_need_a_reason() {
    let valid = valid_pairs();
    assert_eq!(valid.len(), 1 + 2 * 9);
    assert_eq!(valid[0], "counted:none");
    assert!(
        !valid
            .iter()
            .any(|label| label == "skipped:none" || label == "failed:none")
    );
    assert_eq!(
        InputTokenPreflight::new(
            InputTokenPreflightOutcome::Counted,
            InputTokenPreflightReason::None
        ),
        Some(InputTokenPreflight::COUNTED)
    );
}
