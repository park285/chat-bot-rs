use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;

use iris_client::webhook::MessageAdmitter;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use workercontract::{AttemptTotals, DiscardTotals};

use super::{
    Fixture, Handler, Held, Job, Row, assert_released, body, gated, message, next, recorder,
    settings,
};
use crate::consume;
use crate::shared::Shared;
use crate::{Dispatcher, Outcome, Processing, Settings, TransitionLabel};

struct Dropped(mpsc::UnboundedSender<()>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.send(()).ok();
    }
}

struct ReportOnDrop(Processing);

impl Drop for ReportOnDrop {
    fn drop(&mut self) {
        self.0.report(Outcome::Unknown);
    }
}

fn hanging() -> (
    impl Dispatcher,
    mpsc::UnboundedReceiver<()>,
    mpsc::UnboundedReceiver<()>,
) {
    let (started, starts) = mpsc::unbounded_channel();
    let (dropped, drops) = mpsc::unbounded_channel();
    let handler = Handler(move |_: Job| {
        let started = started.clone();
        let guard = Dropped(dropped.clone());
        async move {
            let _guard = guard;
            started.send(()).ok();
            std::future::pending::<()>().await;
        }
    });
    (handler, starts, drops)
}

fn short_jobs() -> Settings {
    Settings {
        job_timeout: Duration::from_millis(100),
        ..settings()
    }
}

#[tokio::test]
async fn timeout_aborts_a_silent_handler_and_retries() {
    let fixture = Fixture::open().await;
    fixture.admit("slow", "slow").await;
    let (handler, mut starts, mut drops) = hanging();
    let running = fixture.start(handler, short_jobs());
    next(&mut starts).await;
    next(&mut drops).await;
    fixture.settled("slow", &Row::pending(1, "timeout")).await;
    running.close().await;
    let attempts = running.inbox.totals().attempts;
    assert_eq!(
        attempts,
        AttemptTotals {
            timeout: 1,
            ..AttemptTotals::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn timeout_lets_a_handler_finish_its_work_within_the_cleanup_grace() {
    let fixture = Fixture::open().await;
    fixture.admit("late", "late").await;
    let handler = Handler(|_: Job| async {
        tokio::time::sleep(Duration::from_millis(400)).await;
    });
    let running = fixture.start(handler, short_jobs());
    fixture.settled("late", &Row::completed()).await;
    running.close().await;
    assert_eq!(
        running.inbox.totals().attempts,
        AttemptTotals {
            success: 1,
            ..AttemptTotals::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn shutdown_lets_a_running_handler_finish_its_work() {
    let fixture = Fixture::open().await;
    fixture.admit("busy", "busy").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(handler, settings());
    let (_job, release) = next(&mut starts).await;
    let inbox = running.inbox.clone();
    let closing = tokio::spawn(async move { inbox.close(Instant::now() + super::PATIENCE).await });
    let shared = Arc::clone(&running.inbox.shared);
    super::wait_until("shutdown", || shared.jobs.is_cancelled()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    release.send(()).ok();
    closing.await.expect("close task").expect("close inbox");
    running.close().await;
    assert_eq!(fixture.row("busy").await, Row::completed());
    fixture.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_handler_finishing_during_forced_shutdown_is_not_replayed() {
    use crate::item::{self, Slot};

    let fixture = Fixture::open().await;
    for (id, reported, child, expected) in [
        ("done", Outcome::Success, None, Row::completed()),
        (
            "uncertain",
            Outcome::Unknown,
            None,
            Row::dead("outcome_unknown"),
        ),
        ("refused", Outcome::Permanent, None, Row::dead("permanent")),
        (
            "child",
            Outcome::Success,
            Some(Outcome::Failed),
            Row::pending(1, "failed"),
        ),
    ] {
        fixture.admit(id, id).await;
        let claimed = fixture.claim_one().await;
        let shared = fixture.shared(settings());
        let generation = shared.dispatch_ready.ready_generation().unwrap();
        let slot = Slot::claim(&shared, &claimed, generation);
        let (started, mut starts) = mpsc::unbounded_channel();
        let handler = Handler(move |job: Job| {
            let (release, wait) = std::sync::mpsc::channel();
            let (finish, receipt) = tokio::sync::oneshot::channel();
            started.send((release, finish)).expect("last poll");
            wait.recv_timeout(super::PATIENCE).expect("release");
            if child.is_some() {
                job.processing.defer(receipt);
            }
            job.processing.report(reported);
            std::future::ready(())
        });
        let mut run = std::pin::pin!(item::run(
            Arc::clone(&shared),
            Arc::new(handler),
            claimed,
            slot
        ));
        let (release, finish) = tokio::select! {
            biased;
            () = &mut run => panic!("handler has not started"),
            release = next(&mut starts) => release,
        };
        shared.jobs.cancel();
        shared.forced.cancel();
        tokio::select! {
            biased;
            () = &mut run => panic!("handler has not returned"),
            () = std::future::ready(()) => {}
        }
        release.send(()).expect("finish last poll");
        run.await;
        if let Some(result) = child {
            assert_eq!(fixture.row(id).await.status, "processing");
            finish.send(result).expect("waiting for receipt");
            shared
                .settled(Instant::now() + super::PATIENCE)
                .await
                .expect("settled");
        }
        assert_eq!(fixture.row(id).await, expected);
        assert_released(&shared);
    }
    fixture.close().await;
}

#[tokio::test]
async fn drop_guard_reporting_unknown_dead_letters_the_aborted_attempt() {
    let fixture = Fixture::open().await;
    fixture.admit("guarded", "guarded").await;
    let handler = Handler(|job: Job| async move {
        let _guard = ReportOnDrop(job.processing.clone());
        std::future::pending::<()>().await;
    });
    let running = fixture.start(handler, short_jobs());
    fixture
        .settled("guarded", &Row::dead("outcome_unknown"))
        .await;
    running.close().await;
    assert_eq!(running.inbox.totals().attempts.outcome_unknown, 1);
    fixture.close().await;
}

#[tokio::test]
async fn parent_cancellation_stops_loops_and_admission_but_not_running_handlers() {
    let fixture = Fixture::open().await;
    fixture.admit("cancel", "cancel").await;
    let (handler, mut starts, mut drops) = hanging();
    let running = fixture.start(handler, settings());
    next(&mut starts).await;
    running.parent.cancel();
    let request = body("after", "after");
    let rejected = running
        .inbox
        .admit_message(&message(&request), &request)
        .await
        .expect_err("stopped admission");
    assert_eq!(
        rejected.to_string(),
        "durable webhook admission stopped: shutting down"
    );
    let shared = Arc::clone(&running.inbox.shared);
    super::wait_until("loops stopped", || shared.tasks.len() == 1).await;
    fixture.admit("later", "later").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        drops.try_recv().is_err(),
        "parent cancellation aborted a running handler"
    );
    assert_eq!(fixture.row("cancel").await.status, "processing");
    assert_eq!(fixture.row("later").await, Row::pending(0, ""));
    running.close().await;
    next(&mut drops).await;
    assert_eq!(fixture.row("cancel").await, Row::pending(1, "shutdown"));
    assert_eq!(running.inbox.failure(), None);
    assert_eq!(running.inbox.totals().admissions.rejected, 1);
    fixture.close().await;
}

#[tokio::test]
async fn close_deadline_still_cancels_running_jobs() {
    let fixture = Fixture::open().await;
    fixture.admit("closing", "closing").await;
    let (handler, mut starts, mut drops) = hanging();
    let running = fixture.start(handler, settings());
    next(&mut starts).await;
    let held = fixture.hold_writer().await;
    let error = running
        .inbox
        .close(Instant::now() + Duration::from_millis(20))
        .await
        .expect_err("close cannot finish while the writer is held");
    assert!(error.pending() > 0, "{error}");
    tokio::time::timeout(Duration::from_millis(100), drops.recv())
        .await
        .expect("running job was not canceled at the close deadline");
    held.release().await;
    running.close().await;
    assert_eq!(fixture.row("closing").await, Row::pending(1, "shutdown"));
    fixture.close().await;
}

#[tokio::test]
async fn shutdown_releases_queued_items_without_consuming_attempts() {
    let fixture = Fixture::open().await;
    fixture.admit("running", "running").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(handler, settings());
    let (job, _release) = next(&mut starts).await;
    assert_eq!(job.message_id, "message:running");
    fixture.admit("queued", "queued").await;
    let inbox = running.inbox.clone();
    super::wait_until("queued item", || {
        inbox.diagnostics().local_buffered_depth == 1 && inbox.shared.dispatch_ready.waiters() == 1
    })
    .await;
    running.close().await;
    assert_eq!(fixture.row("running").await, Row::pending(1, "shutdown"));
    assert_eq!(fixture.row("queued").await, Row::pending(0, ""));
    let totals = running.inbox.totals();
    assert_eq!(
        totals.discarded,
        DiscardTotals {
            stale: 0,
            shutdown: 2
        }
    );
    assert_eq!(totals.attempts, AttemptTotals::default());
    assert_eq!(super::settlements(&running.inbox.diagnostics()), 2);
    fixture.close().await;
}

#[tokio::test]
async fn cancellation_during_claim_releases_items_without_spawning() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "first").await;
    fixture.admit("second", "second").await;
    let shared = fixture.shared(settings());
    let (handler, mut jobs) = recorder();
    let held = fixture.hold_writer().await;
    let consumer = tokio::spawn(consume::run(Arc::clone(&shared), Arc::new(handler)));
    tokio::task::yield_now().await;
    shared.loops.cancel();
    held.release().await;
    consumer.await.expect("consumer exits");
    assert!(jobs.try_recv().is_err(), "claimed item reached the handler");
    assert_eq!(shared.tasks.len(), 0);
    assert_released(&shared);
    assert_eq!(fixture.row("first").await, Row::pending(0, ""));
    assert_eq!(fixture.row("second").await, Row::pending(0, ""));
    let diagnostics = shared.diagnostics();
    assert_eq!(diagnostics.transition(TransitionLabel::Released), 2);
    assert_eq!(super::settlements(&diagnostics), 2);
    let totals = shared.totals.snapshot();
    assert_eq!(
        totals.discarded,
        DiscardTotals {
            stale: 0,
            shutdown: 2,
        }
    );
    assert_eq!(totals.attempts, AttemptTotals::default());
    fixture.close().await;
}

fn batch_settings(batch: usize, cleanup_timeout: Duration) -> Settings {
    Settings {
        queue_size: batch,
        finalize_concurrency: batch,
        finalize_capacity: batch,
        claim_batch_size: batch,
        cleanup_timeout,
        ..settings()
    }
}

async fn admit_batch(fixture: &Fixture, prefix: &str, count: usize) -> Vec<String> {
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let id = format!("{prefix}-{index}");
        fixture.admit(&id, &id).await;
        ids.push(id);
    }
    ids
}

async fn wait_for_processing(fixture: &Fixture, expected: i64) {
    let deadline = Instant::now() + super::PATIENCE;
    while fixture.statuses("processing").await != expected {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected} processing rows"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn start_cancelled_batch(
    fixture: &Fixture,
    shared: &Arc<Shared>,
    expected: i64,
) -> (JoinHandle<()>, Held) {
    let count = u32::try_from(expected).expect("batch count fits u32");
    let permits = shared
        .finalizers
        .acquire_many(count)
        .await
        .expect("hold finalizer permits");
    let held_claim = fixture.hold_writer().await;
    let (handler, _jobs) = recorder();
    let consumer = tokio::spawn(consume::run(Arc::clone(shared), Arc::new(handler)));
    tokio::task::yield_now().await;
    shared.loops.cancel();
    held_claim.release().await;
    wait_for_processing(fixture, expected).await;
    let held_settle = fixture.hold_writer().await;
    drop(permits);
    let wait_shared = Arc::clone(shared);
    super::wait_until("parallel finalizers", || {
        wait_shared.finalizers.available_permits() == 0
    })
    .await;
    (consumer, held_settle)
}

#[tokio::test]
async fn cancellation_releases_multi_item_batch_in_parallel() {
    const BATCH: usize = 4;
    let fixture = Fixture::open().await;
    let ids = admit_batch(&fixture, "parallel", BATCH).await;
    let shared = fixture.shared(batch_settings(BATCH, Duration::from_secs(15)));
    let (consumer, held) = start_cancelled_batch(&fixture, &shared, 4).await;
    held.release().await;
    tokio::time::timeout(super::PATIENCE, consumer)
        .await
        .expect("consumer exits")
        .expect("consumer join");
    assert_eq!(shared.tasks.len(), 0);
    assert_released(&shared);
    for id in &ids {
        assert_eq!(fixture.row(id).await, Row::pending(0, ""));
    }
    let diagnostics = shared.diagnostics();
    assert_eq!(diagnostics.transition(TransitionLabel::Released), 4);
    assert_eq!(super::settlements(&diagnostics), 4);
    assert_eq!(
        shared.totals.snapshot().discarded,
        DiscardTotals {
            stale: 0,
            shutdown: 4,
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn cancellation_batch_timeout_bounds_all_items_together() {
    const BATCH: usize = 4;
    let cleanup_timeout = Duration::from_secs(2);
    let fixture = Fixture::open().await;
    admit_batch(&fixture, "timeout", BATCH).await;
    let shared = fixture.shared(batch_settings(BATCH, cleanup_timeout));
    let (consumer, held) = start_cancelled_batch(&fixture, &shared, 4).await;
    assert!(!consumer.is_finished());
    tokio::time::timeout(cleanup_timeout * 2, consumer)
        .await
        .expect("batch cleanup_timeout must bound all items together")
        .expect("consumer join");
    assert_released(&shared);
    held.release().await;
    fixture.close().await;
}

#[tokio::test]
async fn forced_cancellation_aborts_pending_batch_release_immediately() {
    const BATCH: usize = 4;
    let fixture = Fixture::open().await;
    admit_batch(&fixture, "forced", BATCH).await;
    let shared = fixture.shared(batch_settings(BATCH, Duration::from_secs(15)));
    let (consumer, held) = start_cancelled_batch(&fixture, &shared, 4).await;
    shared.forced.cancel();
    tokio::time::timeout(Duration::from_millis(500), consumer)
        .await
        .expect("forced cancellation must abort pending releases immediately")
        .expect("consumer join");
    assert_released(&shared);
    held.release().await;
    fixture.close().await;
}

#[tokio::test]
async fn a_reader_delayed_past_forced_shutdown_cannot_acquire_a_new_lease() {
    let fixture = Fixture::open().await;
    fixture.admit("waiting", "waiting").await;
    let shared = fixture.shared(settings());
    let (handler, mut received) = recorder();
    let mut readers = tokio::task::JoinSet::new();
    let mut releases = Vec::new();
    for _ in 0..chatbot_state::storage::statedb::options().read_connections {
        let db = Arc::clone(&fixture.state.db);
        let (ready, held) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        releases.push(release);
        let block = move |_: &sqlitedb::rusqlite::Connection| {
            ready.send(()).expect("reader entered");
            wait.recv_timeout(Duration::from_secs(5))
                .expect("release reader");
            Ok::<_, sqlitedb::Error>(())
        };
        readers.spawn(async move { db.read(block).await.expect("reader") });
        held.await.expect("acquired");
    }
    let consumer = shared
        .tasks
        .track_future(consume::run(Arc::clone(&shared), Arc::new(handler)));
    let mut consumer = Box::pin(consumer);
    tokio::select! {
        biased;
        () = &mut consumer => panic!("readers are occupied"),
        () = std::future::ready(()) => {}
    }
    shared
        .close(Instant::now())
        .await
        .expect_err("consumer is waiting for a reader");
    assert!(shared.forced.is_cancelled());
    for release in releases {
        release.send(()).expect("resume");
    }
    readers.join_all().await;
    consumer.await;
    assert_eq!(
        shared.close(Instant::now() + super::PATIENCE).await,
        Err(crate::CloseError::Settlement)
    );
    assert!(received.try_recv().is_err());
    assert_eq!(fixture.row("waiting").await, Row::pending(0, ""));
    fixture.close().await;
}

#[tokio::test]
async fn forced_close_before_batch_release_cannot_confirm_settlement_on_retry() {
    let fixture = Fixture::open().await;
    fixture.admit("waiting", "waiting").await;
    let shared = fixture.shared(settings());
    let active = shared.tasks.token();
    let item = fixture.claim_one().await;
    assert_matches!(
        shared.close(Instant::now()).await,
        Err(crate::CloseError::Deadline { .. })
    );
    shared.release_cancelled([item]).await;
    drop(active);
    assert_eq!(
        shared.close(Instant::now() + super::PATIENCE).await,
        Err(crate::CloseError::Settlement)
    );
    assert_eq!(
        fixture.row("waiting").await,
        Row::terminal("processing", None, 1, "")
    );
    fixture.close().await;
}
