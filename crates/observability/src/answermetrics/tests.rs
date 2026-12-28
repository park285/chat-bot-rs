use super::{DeliveryPhase, FirstProgressOutcome, FirstProgressPhase, PromiseCorrectionStatus};

fn labels<T: Copy + Into<&'static str>>(all: &[T]) -> Vec<&'static str> {
    all.iter().copied().map(Into::into).collect()
}

#[test]
fn label_strings_keep_the_metric_contract() {
    assert_eq!(
        labels(&PromiseCorrectionStatus::ALL),
        [
            "success",
            "unavailable",
            "call_error",
            "still_promise",
            "restricted"
        ]
    );
    assert_eq!(
        labels(&FirstProgressOutcome::ALL),
        [
            "sent",
            "not_triggered",
            "send_failed",
            "canceled",
            "invalid_source_time"
        ]
    );
    assert_eq!(
        labels(&FirstProgressPhase::ALL),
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
        labels(&DeliveryPhase::ALL),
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
        assert_eq!(phase.to_string(), phase.into_str());
    }
}
