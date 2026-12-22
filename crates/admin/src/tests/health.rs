use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chatbot_observability::health::{Dependencies, Dependency, DependencyFuture, ProbeError};
use chatbot_state::testsupport::logs::Logs;

use super::super::{DependencySnapshot, DependencyStatus, Probes, StatusSource, ready_status_text};

#[derive(Clone, Copy)]
enum Answer {
    Up,
    Down,
    Slow(Duration),
    Hang,
}

struct Probe {
    answer: Answer,
    pings: AtomicUsize,
}

impl Probe {
    fn new(answer: Answer) -> Arc<Self> {
        Arc::new(Self {
            answer,
            pings: AtomicUsize::new(0),
        })
    }

    fn pings(&self) -> usize {
        self.pings.load(Ordering::SeqCst)
    }
}

impl Dependency for Probe {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        self.pings.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer;
        Box::pin(async move {
            match answer {
                Answer::Up => Ok(()),
                Answer::Down => Err(ProbeError::from("dependency unavailable")),
                Answer::Slow(delay) => {
                    tokio::time::sleep(delay).await;
                    Ok(())
                }
                Answer::Hang => std::future::pending().await,
            }
        })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        Box::pin(async {})
    }
}

const TIMEOUT: Duration = Duration::from_secs(2);
const TTL: Duration = Duration::from_mins(1);

fn others_down(state: &Arc<Probe>) -> Dependencies {
    Dependencies {
        valkey: Probe::new(Answer::Down),
        iris: Probe::new(Answer::Down),
        state: state.clone(),
    }
}

#[tokio::test(start_paused = true)]
async fn failed_checks_are_problems() {
    let dependencies = Dependencies {
        valkey: Probe::new(Answer::Down),
        iris: Probe::new(Answer::Down),
        state: Probe::new(Answer::Up),
    };
    let probes = Probes::new(dependencies, TIMEOUT, TTL);
    let snapshot = probes.dependency_status().await;
    assert_eq!(snapshot.problems, ["valkey", "iris"]);
    assert_eq!(
        snapshot.dependencies,
        DependencyStatus {
            valkey: false,
            state_db: true,
            iris: false
        }
    );
    assert_eq!(snapshot.status_text(), "degraded");
}

#[tokio::test(start_paused = true)]
async fn healthy_dependencies_are_ready() {
    let dependencies = Dependencies {
        valkey: Probe::new(Answer::Up),
        iris: Probe::new(Answer::Up),
        state: Probe::new(Answer::Up),
    };
    let probes = Probes::new(dependencies, TIMEOUT, TTL);
    let snapshot = probes.dependency_status().await;
    assert_eq!(snapshot.problems, Vec::<&str>::new());
    assert_eq!(snapshot.status_text(), "ready");
}

#[tokio::test(start_paused = true)]
async fn hanging_probes_fail_at_the_shared_deadline() {
    let started = tokio::time::Instant::now();
    let dependencies = Dependencies {
        valkey: Probe::new(Answer::Hang),
        iris: Probe::new(Answer::Hang),
        state: Probe::new(Answer::Hang),
    };
    let probes = Probes::new(dependencies, TIMEOUT, TTL);
    let snapshot = probes.dependency_status().await;
    assert_eq!(snapshot.problems, ["valkey", "iris", "state-db"]);
    assert_eq!(started.elapsed(), TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn a_hanging_valkey_does_not_fail_the_other_probes() {
    let dependencies = Dependencies {
        valkey: Probe::new(Answer::Hang),
        iris: Probe::new(Answer::Slow(Duration::from_millis(1))),
        state: Probe::new(Answer::Up),
    };
    let probes = Probes::new(dependencies, TIMEOUT, TTL);
    assert_eq!(probes.dependency_status().await.problems, ["valkey"]);
}

#[tokio::test(start_paused = true)]
async fn the_snapshot_ages_from_the_end_of_the_evaluation() {
    let state = Probe::new(Answer::Slow(Duration::from_secs(1)));
    let probes = Probes::new(others_down(&state), TIMEOUT, TTL);
    probes.dependency_status().await;
    tokio::time::advance(TTL).await;
    probes.dependency_status().await;
    assert_eq!(state.pings(), 1);
}

#[tokio::test(start_paused = true)]
async fn every_manual_iris_failure_is_logged() {
    let (logs, _guard) = Logs::capture();
    let dependencies = Dependencies {
        valkey: Probe::new(Answer::Down),
        iris: Probe::new(Answer::Down),
        state: Probe::new(Answer::Up),
    };
    let probes = Probes::new(dependencies, TIMEOUT, Duration::ZERO);
    probes.dependency_status().await;
    tokio::time::advance(Duration::from_millis(1)).await;
    probes.dependency_status().await;
    assert_eq!(logs.count("iris_ready_probe_failed"), 2);
    assert_eq!(
        logs.field("iris_ready_probe_failed", "error"),
        "dependency unavailable"
    );
}

#[tokio::test(start_paused = true)]
async fn snapshots_are_cached_for_the_ttl() {
    let state = Probe::new(Answer::Up);
    let probes = Probes::new(others_down(&state), TIMEOUT, TTL);
    let first = probes.dependency_status().await;
    tokio::time::advance(TTL).await;
    assert_eq!(probes.dependency_status().await, first);
    assert_eq!(state.pings(), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    probes.dependency_status().await;
    assert_eq!(state.pings(), 2);
}

#[tokio::test(start_paused = true)]
async fn concurrent_callers_share_one_evaluation() {
    let state = Probe::new(Answer::Slow(Duration::from_secs(1)));
    let probes = Probes::new(others_down(&state), TIMEOUT, TTL);
    let (first, second, third) = tokio::join!(
        probes.dependency_status(),
        probes.dependency_status(),
        probes.dependency_status()
    );
    assert_eq!(state.pings(), 1);
    assert_eq!(first, second);
    assert_eq!(second, third);
}

#[test]
fn problems_decide_flags_and_status_text() {
    let snapshot = DependencySnapshot::from_problems(vec!["state-db", "webhook-inbox"]);
    assert_eq!(
        snapshot.dependencies,
        DependencyStatus {
            valkey: true,
            state_db: false,
            iris: true
        }
    );
    assert_eq!(ready_status_text(&[]), "ready");
    assert_eq!(ready_status_text(&["webhook-inbox"]), "degraded");
}
