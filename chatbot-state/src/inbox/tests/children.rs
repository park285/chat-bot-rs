use std::time::Duration;

use chatbot_platform::analytics::{self, Provider};
use tokio::sync::{mpsc, oneshot};
use workercontract::{AttemptTotals, WorkerTotals};

use super::{Fixture, Handler, Job, Row, next, settings};
use crate::inbox::{Dispatcher, Outcome, Settings};

type Finish = oneshot::Sender<Outcome>;

fn deferring(pending: bool) -> (impl Dispatcher, mpsc::UnboundedReceiver<Finish>) {
    let (sender, finishes) = mpsc::unbounded_channel();
    let handler = Handler(move |job: Job| {
        let sender = sender.clone();
        async move {
            let (finish, child) = oneshot::channel();
            job.processing.defer(child);
            sender.send(finish).ok();
            if pending {
                std::future::pending::<()>().await;
            }
        }
    });
    (handler, finishes)
}

async fn child_outcome(outcome: Outcome) -> WorkerTotals {
    let fixture = Fixture::open().await;
    let id = outcome.as_str();
    fixture.admit(id, id).await;
    let (handler, mut finishes) = deferring(false);
    let running = fixture.start(handler, settings());
    next(&mut finishes).await.send(outcome).ok();
    fixture
        .settled(id, &Row::pending(1, outcome.as_str()))
        .await;
    running.close().await;
    let totals = running.inbox.totals();
    fixture.close().await;
    totals
}

#[tokio::test]
async fn success_waits_for_the_tracked_child() {
    let fixture = Fixture::open().await;
    fixture.admit("async", "async").await;
    let (handler, mut finishes) = deferring(false);
    let running = fixture.start(handler, settings());
    let finish = next(&mut finishes).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(fixture.row("async").await.status, "processing");
    finish.send(Outcome::Success).ok();
    fixture.settled("async", &Row::completed()).await;
    running.close().await;
    assert_eq!(running.inbox.totals().attempts.success, 1);
    fixture.close().await;
}

#[tokio::test]
async fn analytics_waits_for_the_child_and_keeps_its_failure() {
    let fixture = Fixture::open().await;
    fixture.admit("observed", "observed").await;
    let (handler, mut finishes) = deferring(false);
    let running = fixture.start(handler, settings());
    let finish = next(&mut finishes).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(fixture.observed.taken().len(), 0);
    finish.send(Outcome::Failed).ok();
    fixture
        .settled("observed", &Row::pending(1, Outcome::Failed.as_str()))
        .await;
    running.close().await;
    let observed = fixture.observed.taken();
    let recorded: Vec<_> = observed
        .iter()
        .map(|observation| {
            (
                observation.provider,
                observation.model.as_str(),
                observation.operation.as_str(),
                observation.outcome,
                observation.duration > Duration::ZERO,
            )
        })
        .collect();
    assert_eq!(
        recorded,
        vec![(
            Provider::Chatbot,
            "webhook",
            "request",
            Some(analytics::Outcome::Failed),
            true
        )]
    );
    fixture.close().await;
}

#[tokio::test]
async fn child_outcomes_after_the_handler_ran_consume_an_attempt() {
    let cases = [
        (Outcome::Shutdown, AttemptTotals::default(), 1),
        (
            Outcome::Timeout,
            AttemptTotals {
                timeout: 1,
                ..AttemptTotals::default()
            },
            0,
        ),
        (Outcome::Rejected, AttemptTotals::default(), 0),
        (
            Outcome::Canceled,
            AttemptTotals {
                canceled: 1,
                ..AttemptTotals::default()
            },
            0,
        ),
    ];
    for (outcome, attempts, shutdown) in cases {
        let totals = child_outcome(outcome).await;
        let counted = (
            totals.attempts,
            totals.discarded.shutdown,
            totals.discarded.stale,
        );
        assert_eq!(counted, (attempts, shutdown, 0), "{outcome:?}");
    }
}

#[tokio::test]
async fn pending_child_releases_the_finalizer_reservation() {
    let fixture = Fixture::open().await;
    fixture.admit("waiting", "waiting").await;
    fixture.admit("claimed", "claimed").await;
    let (handler, mut finishes) = deferring(false);
    let limits = Settings {
        finalize_capacity: 1,
        ..settings()
    };
    let running = fixture.start(handler, limits);
    let first = next(&mut finishes).await;
    let second = next(&mut finishes).await;
    assert_eq!(fixture.statuses("processing").await, 2);
    first.send(Outcome::Success).ok();
    second.send(Outcome::Success).ok();
    fixture.settled("waiting", &Row::completed()).await;
    fixture.settled("claimed", &Row::completed()).await;
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn dropped_child_sender_is_outcome_unknown() {
    let fixture = Fixture::open().await;
    fixture.admit("dropped", "dropped").await;
    let (handler, mut finishes) = deferring(false);
    let running = fixture.start(handler, settings());
    drop(next(&mut finishes).await);
    fixture
        .settled("dropped", &Row::dead("outcome_unknown"))
        .await;
    running.close().await;
    assert_eq!(running.inbox.totals().attempts.outcome_unknown, 1);
    fixture.close().await;
}

#[tokio::test]
async fn child_registered_by_a_timed_out_handler_is_still_joined() {
    let fixture = Fixture::open().await;
    fixture.admit("late", "late").await;
    let (handler, mut finishes) = deferring(true);
    let limits = Settings {
        job_timeout: Duration::from_millis(100),
        ..settings()
    };
    let running = fixture.start(handler, limits);
    let finish = next(&mut finishes).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fixture.row("late").await.status, "processing");
    finish.send(Outcome::Success).ok();
    fixture.settled("late", &Row::pending(1, "timeout")).await;
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn unknown_child_waits_for_a_busy_writer_without_replaying() {
    let fixture = Fixture::open().await;
    fixture.admit("busy-writer", "busy-writer").await;
    let (handler, mut finishes) = deferring(false);
    let running = fixture.start(handler, settings());
    let finish = next(&mut finishes).await;
    let held = fixture.hold_writer().await;
    finish.send(Outcome::Unknown).ok();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fixture.row("busy-writer").await.status, "processing");
    held.release().await;
    fixture
        .settled("busy-writer", &Row::dead("outcome_unknown"))
        .await;
    running.close().await;
    fixture.close().await;
}
