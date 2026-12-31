use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, sleep, timeout};

use super::prune::{Behavior, Calls, Saturations, policy};
use crate::question::{Pruner, Retention, Rotation, SaturationObserver, StopError};

fn retention(calls: &Calls, behavior: Behavior, interval: Duration) -> Arc<Retention> {
    let observer: Arc<dyn SaturationObserver> = Arc::new(Saturations::default());
    let policy = policy().with_interval(interval).expect("interval");
    Arc::new(Retention::new(
        Rotation::new(vec![calls.target("t", behavior)]),
        policy,
        observer,
    ))
}

async fn wait_until(mut ready: impl FnMut() -> bool) {
    timeout(Duration::from_secs(60), async {
        while !ready() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("condition reached");
}

#[tokio::test(start_paused = true)]
async fn pruner_runs_immediately_and_then_periodically() {
    let calls = Calls::default();
    let pruner = Pruner::start(retention(
        &calls,
        Behavior::Drained,
        Duration::from_millis(10),
    ));
    wait_until(|| calls.names().len() >= 2).await;
    pruner
        .stop(Instant::now() + Duration::from_secs(1))
        .await
        .expect("stop");
}

#[tokio::test(start_paused = true)]
async fn stop_cancels_a_blocked_pass_and_waits_for_exit() {
    let calls = Calls::default();
    let retention = retention(&calls, Behavior::Pending, Duration::from_secs(3600));
    let pruner = Pruner::start(Arc::clone(&retention));
    wait_until(|| !calls.names().is_empty()).await;
    pruner
        .stop(Instant::now() + Duration::from_secs(1))
        .await
        .expect("stop");
    assert_eq!(Arc::strong_count(&retention), 1);
}

#[tokio::test(start_paused = true)]
async fn stop_reports_a_pruner_that_panicked() {
    let calls = Calls::default();
    let pruner = Pruner::start(retention(
        &calls,
        Behavior::Panic,
        Duration::from_secs(3600),
    ));
    wait_until(|| pruner.is_finished()).await;
    let stopped = pruner.stop(Instant::now() + Duration::from_secs(1)).await;
    assert_matches!(stopped, Err(StopError::Failed(_)), "{stopped:?}");
}

#[tokio::test(start_paused = true)]
async fn dropping_the_pruner_cancels_its_task() {
    let calls = Calls::default();
    let retention = retention(&calls, Behavior::Pending, Duration::from_secs(3600));
    let pruner = Pruner::start(Arc::clone(&retention));
    wait_until(|| !calls.names().is_empty()).await;
    drop(pruner);
    wait_until(|| Arc::strong_count(&retention) == 1).await;
}
