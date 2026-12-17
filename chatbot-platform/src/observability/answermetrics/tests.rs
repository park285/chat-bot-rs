use super::{DeliveryPhase, FirstProgressOutcome, FirstProgressPhase, PromiseCorrectionStatus};

fn labels<T: Copy>(all: &[T], label: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().copied().map(label).collect()
}

#[test]
fn label_strings_keep_the_metric_contract() {
    assert_eq!(
        labels(
            &PromiseCorrectionStatus::ALL,
            PromiseCorrectionStatus::as_str
        ),
        [
            "success",
            "unavailable",
            "call_error",
            "still_promise",
            "restricted"
        ]
    );
    assert_eq!(
        labels(&FirstProgressOutcome::ALL, FirstProgressOutcome::as_str),
        [
            "sent",
            "not_triggered",
            "send_failed",
            "canceled",
            "invalid_source_time"
        ]
    );
    assert_eq!(
        labels(&FirstProgressPhase::ALL, FirstProgressPhase::as_str),
        [
            "source_to_admission",
            "inbox_wait",
            "pre_generation",
            "timer_wait",
            "iris_confirmation"
        ]
    );
}

#[test]
fn delivery_phases_are_listed_in_delivery_order() {
    assert_eq!(
        labels(&DeliveryPhase::ALL, DeliveryPhase::as_str),
        [
            "output_prepare",
            "outbox_stage",
            "iris_admission",
            "iris_confirmation",
            "outbox_mark_delivered"
        ]
    );
    for (position, phase) in DeliveryPhase::ALL.into_iter().enumerate() {
        assert_eq!(phase.index(), position);
        assert_eq!(phase.to_string(), phase.as_str());
    }
}
