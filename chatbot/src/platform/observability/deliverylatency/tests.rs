use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{Observer, Tracker};
use crate::platform::observability::answermetrics::DeliveryPhase;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    Total(Duration),
    Phase(DeliveryPhase, Duration),
}

#[derive(Default)]
struct Recorded(Mutex<Vec<Seen>>);

impl Recorded {
    fn seen(&self) -> Vec<Seen> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn push(&self, seen: Seen) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(seen);
    }
}

impl Observer for Recorded {
    fn observe_answer_post_generation(&self, total: Duration) {
        self.push(Seen::Total(total));
    }

    fn observe_answer_delivery_phase(&self, phase: DeliveryPhase, duration: Duration) {
        self.push(Seen::Phase(phase, duration));
    }
}

#[tokio::test(start_paused = true)]
async fn attempts_aggregate_per_phase_and_finish_reports_once_in_phase_order() {
    let recorded = Arc::new(Recorded::default());
    let tracker = Tracker::start(recorded.clone());
    tracker.add(DeliveryPhase::IrisConfirmation, Duration::ZERO);
    tracker.add(DeliveryPhase::IrisAdmission, Duration::from_millis(10));
    tracker.add(DeliveryPhase::IrisAdmission, Duration::from_millis(20));
    tracker.add(DeliveryPhase::OutputPrepare, Duration::from_millis(5));
    tokio::time::advance(Duration::from_millis(70)).await;
    tracker.finish();
    tracker.finish();
    tracker.add(DeliveryPhase::OutboxMarkDelivered, Duration::from_secs(1));
    drop(tracker);
    assert_eq!(
        recorded.seen(),
        vec![
            Seen::Total(Duration::from_millis(70)),
            Seen::Phase(DeliveryPhase::OutputPrepare, Duration::from_millis(5)),
            Seen::Phase(DeliveryPhase::IrisAdmission, Duration::from_millis(30)),
            Seen::Phase(DeliveryPhase::IrisConfirmation, Duration::ZERO),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn dropping_an_unfinished_tracker_reports_the_partial_delivery() {
    let recorded = Arc::new(Recorded::default());
    let tracker = Tracker::start(recorded.clone());
    tracker.add(DeliveryPhase::OutboxStage, Duration::from_millis(3));
    drop(tracker);
    assert_eq!(
        recorded.seen(),
        vec![
            Seen::Total(Duration::ZERO),
            Seen::Phase(DeliveryPhase::OutboxStage, Duration::from_millis(3)),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn saturating_totals_never_panic_on_extreme_durations() {
    let recorded = Arc::new(Recorded::default());
    let tracker = Tracker::start(recorded.clone());
    tracker.add(DeliveryPhase::OutboxStage, Duration::MAX);
    tracker.add(DeliveryPhase::OutboxStage, Duration::MAX);
    tracker.finish();
    assert_eq!(
        recorded.seen()[1],
        Seen::Phase(DeliveryPhase::OutboxStage, Duration::MAX)
    );
}
