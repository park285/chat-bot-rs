use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_platform::observability::Metrics;
use chatbot_state::testsupport::TempState;
use chatbot_state::testsupport::logs::Logs;
use tokio::time::sleep;

use crate::question::{
    MAX_PRUNE_BATCH, MAX_PRUNE_ROUNDS, PassReport, Policy, PolicyError, PruneError, Retention,
    Rotation, SaturationObserver, Target, TargetFailure, state_targets,
};

#[derive(Clone, Copy)]
pub(super) enum Behavior {
    Drained,
    Full,
    Fail,
    Slow(Duration),
    Pending,
    Panic,
}

impl Behavior {
    async fn run(self, limit: usize) -> Result<usize, PruneError> {
        match self {
            Self::Drained => Ok(0),
            Self::Full => Ok(limit),
            Self::Fail => Err(PruneError::from("prune target unavailable")),
            Self::Slow(delay) => {
                sleep(delay).await;
                Ok(0)
            }
            Self::Pending => std::future::pending().await,
            Self::Panic => panic!("prune target panicked"),
        }
    }
}

type Recorded = Vec<(&'static str, SystemTime)>;

#[derive(Clone, Default)]
pub(super) struct Calls(Arc<Mutex<Recorded>>);

impl Calls {
    pub(super) fn names(&self) -> Vec<&'static str> {
        self.locked().iter().map(|(name, _)| *name).collect()
    }

    fn boundaries(&self) -> Vec<SystemTime> {
        self.locked().iter().map(|(_, before)| *before).collect()
    }

    fn clear(&self) {
        self.locked().clear();
    }

    fn locked(&self) -> MutexGuard<'_, Recorded> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn target(&self, name: &'static str, behavior: Behavior) -> Target {
        let calls = self.clone();
        Target::new(name, move |before, limit, _deadline| {
            calls.locked().push((name, before));
            behavior.run(limit)
        })
    }
}

#[derive(Default)]
pub(super) struct Saturations(AtomicUsize);

impl Saturations {
    fn count(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
}

impl SaturationObserver for Saturations {
    fn prune_saturated(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

pub(super) fn policy() -> Policy {
    Policy::new(30, Duration::from_secs(5)).expect("valid policy")
}

fn retention(targets: Vec<Target>, observer: &Arc<Saturations>) -> Retention {
    let observer: Arc<dyn SaturationObserver> = observer.clone();
    Retention::new(Rotation::new(targets), policy(), observer)
}

fn failure(target: &'static str) -> TargetFailure {
    TargetFailure {
        target,
        error: "prune target unavailable".to_owned(),
    }
}

const NAMES: [&str; 7] = ["t0", "t1", "t2", "t3", "t4", "t5", "t6"];

#[tokio::test]
async fn every_target_leads_one_pass_in_turn() {
    let calls = Calls::default();
    let targets = NAMES
        .iter()
        .map(|name| calls.target(name, Behavior::Drained))
        .collect();
    let retention = retention(targets, &Arc::default());
    let mut leaders = Vec::new();
    for _ in NAMES {
        calls.clear();
        retention.run_pass(SystemTime::now()).await;
        let order = calls.names();
        assert_eq!(order.len(), NAMES.len());
        leaders.push(order[0]);
    }
    assert_eq!(leaders, NAMES.to_vec());
}

#[tokio::test]
async fn pass_uses_the_retention_boundary() {
    let calls = Calls::default();
    let retention = retention(vec![calls.target("t0", Behavior::Drained)], &Arc::default());
    let now = UNIX_EPOCH + Duration::from_hours(500_000);
    retention.run_pass(now).await;
    assert_eq!(
        calls.boundaries(),
        vec![now - Duration::from_hours(30 * 24)]
    );
    let early = UNIX_EPOCH + Duration::from_secs(5);
    retention.run_pass(early).await;
    assert_eq!(calls.boundaries()[1], UNIX_EPOCH);
}

#[tokio::test]
async fn saturated_target_stops_after_the_round_budget_and_signals_once() {
    let calls = Calls::default();
    let saturations = Arc::new(Saturations::default());
    let retention = retention(vec![calls.target("full", Behavior::Full)], &saturations);
    let (logs, _guard) = Logs::capture();
    let report = retention.run_pass(SystemTime::now()).await;
    assert_eq!(calls.names().len(), MAX_PRUNE_ROUNDS);
    assert_eq!(report.saturated, vec!["full"]);
    assert_eq!(saturations.count(), 1);
    assert_eq!(logs.count("question_usage_prune_saturated"), 1);
    assert_eq!(logs.field("question_usage_prune_saturated", "batches"), "4");
    assert_eq!(
        logs.field("question_usage_prune_saturated", "batch_size"),
        "1000"
    );
}

#[tokio::test]
async fn drained_targets_run_once_without_saturation() {
    let calls = Calls::default();
    let saturations = Arc::new(Saturations::default());
    let retention = retention(vec![calls.target("empty", Behavior::Drained)], &saturations);
    let (logs, _guard) = Logs::capture();
    let report = retention.run_pass(SystemTime::now()).await;
    assert_eq!((report.calls, report.rounds), (1, 1));
    assert_eq!(saturations.count(), 0);
    assert_eq!(logs.count("question_usage_prune_saturated"), 0);
}

#[tokio::test]
async fn only_targets_with_full_batches_run_again() {
    let calls = Calls::default();
    let targets = vec![
        calls.target("full", Behavior::Full),
        calls.target("empty", Behavior::Drained),
    ];
    let report = retention(targets, &Arc::default())
        .run_pass(SystemTime::now())
        .await;
    assert_eq!(report.calls, MAX_PRUNE_ROUNDS + 1);
    assert_eq!(
        calls
            .names()
            .iter()
            .filter(|name| **name == "empty")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_failing_target_does_not_starve_the_others() {
    let calls = Calls::default();
    let targets = vec![
        calls.target("broken", Behavior::Fail),
        calls.target("full", Behavior::Full),
        calls.target("empty", Behavior::Drained),
    ];
    let (logs, _guard) = Logs::capture();
    let report = retention(targets, &Arc::default())
        .run_pass(SystemTime::now())
        .await;
    assert_eq!(report.failures, vec![failure("broken")]);
    assert_eq!(report.saturated, vec!["full"]);
    let names = calls.names();
    assert_eq!(names.iter().filter(|name| **name == "broken").count(), 1);
    assert_eq!(
        names.iter().filter(|name| **name == "full").count(),
        MAX_PRUNE_ROUNDS
    );
    assert_eq!(logs.count("question_usage_prune_failed"), 1);
    assert_eq!(
        logs.field("question_usage_prune_failed", "domain"),
        "broken"
    );
}

#[tokio::test]
async fn worst_case_pass_is_bounded_by_rounds_and_targets() {
    let calls = Calls::default();
    let targets = NAMES
        .iter()
        .map(|name| calls.target(name, Behavior::Full))
        .collect();
    let saturations = Arc::new(Saturations::default());
    let report = retention(targets, &saturations)
        .run_pass(SystemTime::now())
        .await;
    assert_eq!(report.calls, NAMES.len() * MAX_PRUNE_ROUNDS);
    assert_eq!(report.calls * MAX_PRUNE_BATCH, 28_000);
    assert_eq!(report.saturated.len(), NAMES.len());
    assert_eq!(saturations.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn pass_stops_starting_targets_after_its_deadline() {
    let calls = Calls::default();
    let targets = vec![
        calls.target("slow", Behavior::Slow(Duration::from_secs(10))),
        calls.target("late", Behavior::Drained),
    ];
    let (logs, _guard) = Logs::capture();
    let report = retention(targets, &Arc::default())
        .run_pass(SystemTime::now())
        .await;
    assert_eq!(
        report,
        PassReport {
            calls: 1,
            rounds: 1,
            saturated: Vec::new(),
            failures: Vec::new(),
            expired: true
        }
    );
    assert_eq!(calls.names(), vec!["slow"]);
    assert_eq!(logs.count("question_usage_prune_failed"), 1);
}

#[test]
fn policy_rejects_values_that_cannot_work() {
    assert_eq!(
        Policy::new(0, Duration::from_secs(1)),
        Err(PolicyError::RetentionDays)
    );
    assert_eq!(
        Policy::new(u64::MAX, Duration::from_secs(1)),
        Err(PolicyError::RetentionDays)
    );
    assert_eq!(
        Policy::new(30, Duration::ZERO),
        Err(PolicyError::PassTimeout)
    );
    assert_eq!(
        policy().with_interval(Duration::ZERO),
        Err(PolicyError::Interval)
    );
    assert_eq!(policy().interval(), Duration::from_hours(1));
}

#[tokio::test]
async fn state_targets_prune_every_state_domain_in_order() {
    let state = TempState::open().await;
    let rotation = Rotation::new(state_targets(&state.db));
    assert_eq!(
        rotation.names(),
        vec![
            "draw_claims",
            "draw_operations",
            "question_replies",
            "turn_applications",
            "session_deletions",
            "ai_usage_ledger",
            "image_usage"
        ]
    );
    let metrics: Arc<dyn SaturationObserver> = Arc::new(Metrics::default());
    let report = Retention::new(rotation, policy(), metrics)
        .run_pass(SystemTime::now())
        .await;
    assert_eq!(
        (report.calls, report.failures, report.expired),
        (7, Vec::new(), false)
    );
    state.close().await;
}

#[tokio::test]
async fn state_targets_stop_at_the_pass_deadline_behind_a_held_writer() {
    let state = TempState::open().await;
    let release = state.hold_writer().await;
    let metrics: Arc<dyn SaturationObserver> = Arc::new(Metrics::default());
    let policy = Policy::new(30, Duration::from_millis(200)).expect("policy");
    let retention = Retention::new(Rotation::new(state_targets(&state.db)), policy, metrics);
    let report = tokio::time::timeout(
        Duration::from_secs(5),
        retention.run_pass(SystemTime::now()),
    )
    .await
    .expect("pass ends at its deadline");
    assert!(report.expired);
    assert_eq!(report.calls, 1);
    assert_eq!(report.failures.len(), 1);
    drop(release);
    state.close().await;
}
