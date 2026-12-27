use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chatbot_features::types::{ChildJob, Finalization, JobOutcome, JobRun, MessageContext};
use chatbot_inbox::{Outcome, Processing};
use chatbot_state::testsupport::logs::Logs;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout};
use tokio_util::sync::CancellationToken;

use super::{Lane, LaneSettings, SettingsError};
use crate::scope::Attribution;

const SECOND: Duration = Duration::from_secs(1);

fn settings(workers: usize, queue_capacity: usize) -> LaneSettings {
    LaneSettings {
        workers,
        queue_capacity,
        cleanup_timeout: SECOND,
        finalize_concurrency: 4,
        finalize_capacity: 4096,
    }
}

type Settled = mpsc::UnboundedSender<(JobOutcome, Outcome)>;

fn job(run: JobRun, settled: &Settled, timeout: Duration) -> ChildJob {
    let settled = settled.clone();
    ChildJob {
        kind: "test",
        timeout,
        max_queue_age: Duration::ZERO,
        paid_work: None,
        run,
        settle: Box::new(move |_, outcome| {
            Box::pin(async move {
                let reported =
                    Attribution::stage().map_or(Outcome::Unknown, |stage| stage.reported());
                settled.send((outcome, reported)).ok();
                outcome.into()
            })
        }),
    }
}

fn instant() -> JobRun {
    Box::new(|_| Box::pin(async {}))
}

fn blocked(gate: &Arc<Notify>) -> JobRun {
    let gate = Arc::clone(gate);
    Box::new(move |_| Box::pin(async move { gate.notified().await }))
}

fn entered(entered: &Arc<Notify>, gate: &Arc<Notify>) -> JobRun {
    let (entered, gate) = (Arc::clone(entered), Arc::clone(gate));
    Box::new(move |_| {
        Box::pin(async move {
            entered.notify_one();
            gate.notified().await;
        })
    })
}

fn counted(started: &Arc<AtomicUsize>) -> JobRun {
    let started = Arc::clone(started);
    Box::new(move |_| {
        Box::pin(async move {
            started.fetch_add(1, Ordering::SeqCst);
        })
    })
}

fn lane(workers: usize, queue_capacity: usize) -> Lane {
    Lane::start("test", settings(workers, queue_capacity)).unwrap_or_else(|error| panic!("{error}"))
}

#[tokio::test]
async fn successful_job_settles_once_with_its_reports() {
    let lane = lane(1, 4);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let run: JobRun = Box::new(|_| Box::pin(async { Attribution::report(Outcome::Permanent) }));
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(run, &tx, SECOND)
        )
        .await
    );
    assert_eq!(
        rx.recv().await,
        Some((JobOutcome::Success, Outcome::Permanent))
    );
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn reports_made_while_building_the_job_stay_with_its_settlement() {
    let lane = lane(1, 4);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let run: JobRun = Box::new(|_| {
        Attribution::report(Outcome::Permanent);
        Box::pin(async {})
    });
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(run, &tx, SECOND)
        )
        .await
    );
    assert_eq!(
        rx.recv().await,
        Some((JobOutcome::Success, Outcome::Permanent))
    );
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn panic_while_building_the_job_settles_panic_once() {
    let lane = lane(1, 4);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let run: JobRun = Box::new(|_| panic!("job construction exploded"));
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(run, &tx, SECOND)
        )
        .await
    );
    drop(tx);
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Panic)
    );
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn closed_lane_rejects_and_still_settles_once() {
    let lane = lane(1, 4);
    lane.shut();
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(
        !lane
            .submit(
                &Processing::default(),
                &MessageContext::default(),
                job(instant(), &tx, SECOND)
            )
            .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Rejected)
    );
    assert_eq!(lane.drained(Instant::now() + SECOND).await, Ok(()));
    assert!(rx.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn queued_job_past_its_age_goes_stale() {
    let lane = lane(1, 4);
    let gate = Arc::new(Notify::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let processing = Processing::default();
    assert!(
        lane.submit(
            &processing,
            &MessageContext::default(),
            job(blocked(&gate), &tx, Duration::from_secs(60))
        )
        .await
    );
    let mut aged = job(instant(), &tx, SECOND);
    aged.max_queue_age = Duration::from_millis(50);
    assert!(
        lane.submit(&processing, &MessageContext::default(), aged)
            .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Stale)
    );
    assert_eq!(lane.0.board().queue_values(Instant::now()).0, 0);
    gate.notify_one();
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Success)
    );
}

#[tokio::test(start_paused = true)]
async fn job_past_its_timeout_is_dropped_and_settles_timeout() {
    let lane = lane(1, 4);
    let gate = Arc::new(Notify::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(blocked(&gate), &tx, SECOND)
        )
        .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Timeout)
    );
    assert_eq!(lane.totals().attempts.timeout, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_completed_last_poll_wins_over_a_lane_abort() {
    for (shutdown, yields, expected) in [
        (false, true, JobOutcome::Timeout),
        (true, true, JobOutcome::Shutdown),
        (false, false, JobOutcome::Success),
        (true, false, JobOutcome::Success),
    ] {
        let lane = lane(1, 1);
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let handle = tokio::spawn(async move {
            started.send(()).expect("last poll");
            wait.recv_timeout(Duration::from_secs(5)).expect("release");
            if yields {
                tokio::task::yield_now().await;
            }
        });
        running.await.expect("job running");
        let deadline = if shutdown {
            lane.shut();
            None
        } else {
            Some(Instant::now() - SECOND)
        };
        let mut outcome = std::pin::pin!(lane.0.run(handle, deadline));
        tokio::select! {
            biased;
            result = &mut outcome => panic!("job has not returned: {result:?}"),
            () = std::future::ready(()) => {}
        }
        release.send(()).expect("finish last poll");
        assert_eq!(
            outcome.await,
            expected,
            "shutdown={shutdown}, yields={yields}"
        );
        lane.close(Instant::now() + SECOND).await.expect("drain");
    }
}

#[tokio::test]
async fn panicking_job_settles_panic() {
    let lane = lane(1, 4);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let run: JobRun = Box::new(|_| Box::pin(async { panic!("job exploded") }));
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(run, &tx, SECOND)
        )
        .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Panic)
    );
}

struct PanicOnAbort;

impl Drop for PanicOnAbort {
    fn drop(&mut self) {
        panic!("job cleanup exploded");
    }
}

struct PanickingPayload;

impl Drop for PanickingPayload {
    fn drop(&mut self) {
        std::panic::panic_any(PanicOnAbort);
    }
}

struct SubmitOnWake {
    lane: Lane,
    settled: Settled,
}

impl std::task::Wake for SubmitOnWake {
    fn wake(self: Arc<Self>) {
        let parent = Processing::default();
        let meta = MessageContext::default();
        let child = job(instant(), &self.settled, SECOND);
        let mut submit = std::pin::pin!(self.lane.submit(&parent, &meta, child));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let _ = submit.as_mut().poll(&mut cx);
    }
}

#[tokio::test(start_paused = true)]
async fn the_parent_can_reuse_the_only_reservation_on_its_first_wake() {
    let lane = Lane::start(
        "test",
        LaneSettings {
            finalize_concurrency: 1,
            finalize_capacity: 1,
            ..settings(1, 1)
        },
    )
    .expect("lane");
    let first = Processing::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(
        lane.submit(
            &first,
            &MessageContext::default(),
            job(instant(), &tx, SECOND)
        )
        .await
    );
    let wake = std::task::Waker::from(Arc::new(SubmitOnWake {
        lane: lane.clone(),
        settled: tx,
    }));
    let mut result = std::pin::pin!(first.settled());
    assert!(
        result
            .as_mut()
            .poll(&mut std::task::Context::from_waker(&wake))
            .is_pending()
    );
    for _ in 0..2 {
        let (outcome, _) = timeout(SECOND, rx.recv())
            .await
            .expect("settled")
            .expect("callback");
        assert_eq!(outcome, JobOutcome::Success);
    }
    assert_eq!(result.await, Outcome::Success);
    lane.close(Instant::now() + SECOND).await.expect("drain");
    assert!(rx.try_recv().is_err());
}

fn panicking_capture() -> JobRun {
    let cleanup = PanicOnAbort;
    Box::new(move |_| Box::pin(async move { drop(cleanup) }))
}

#[tokio::test(start_paused = true)]
async fn discarded_capture_panic_preserves_shutdown_and_returns_the_only_reservation() {
    let (logs, _guard) = Logs::capture();
    let lane = Lane::start(
        "test",
        LaneSettings {
            finalize_concurrency: 1,
            finalize_capacity: 1,
            ..settings(1, 1)
        },
    )
    .expect("lane");
    let (tx, mut rx) = mpsc::unbounded_channel();
    lane.quiesce();
    for run in [panicking_capture(), instant()] {
        let processing = Processing::default();
        assert!(
            lane.submit(
                &processing,
                &MessageContext::default(),
                job(run, &tx, SECOND)
            )
            .await
        );
        assert_eq!(processing.settled().await, Outcome::Shutdown);
        assert_eq!(rx.try_recv().unwrap().0, JobOutcome::Shutdown);
    }
    lane.close(Instant::now() + SECOND).await.expect("drain");
    assert!(rx.try_recv().is_err());
    assert_eq!(logs.count("managed_worker_job_panicked"), 1);
}

#[tokio::test(start_paused = true)]
async fn rejected_capture_panic_does_not_bypass_either_refusal_finalizer() {
    let (logs, _guard) = Logs::capture();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let lane = saturated(&tx).await;
    let release = CancellationToken::new();
    let meta = MessageContext::default();
    let reserved = Processing::default();
    let mut refused = stalled(&release, &tx);
    refused.run = panicking_capture();
    assert!(!lane.submit(&reserved, &meta, refused).await);
    let caller = Processing::default();
    assert!(
        !lane
            .submit(&caller, &meta, job(panicking_capture(), &tx, SECOND))
            .await
    );
    assert_eq!(caller.settled().await, Outcome::Rejected);
    assert_eq!(rx.try_recv().unwrap().0, JobOutcome::Rejected);
    release.cancel();
    assert_eq!(reserved.settled().await, Outcome::Rejected);
    assert_eq!(rx.try_recv().unwrap().0, JobOutcome::Rejected);
    lane.close(Instant::now() + SECOND).await.expect("drain");
    assert_eq!(logs.count("managed_worker_job_panicked"), 2);
}

#[tokio::test(start_paused = true)]
async fn stale_capture_panic_keeps_the_discard_reason() {
    let (logs, _guard) = Logs::capture();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let lane = lane(1, 1);
    let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (processing, meta) = (Processing::default(), MessageContext::default());
    let running = job(entered(&started, &release), &tx, LONG);
    assert!(lane.submit(&Processing::default(), &meta, running).await);
    started.notified().await;
    let mut aged = job(panicking_capture(), &tx, SECOND);
    aged.max_queue_age = Duration::from_millis(20);
    assert!(lane.submit(&processing, &meta, aged).await);
    assert_eq!(processing.settled().await, Outcome::Stale);
    assert_eq!(rx.try_recv().unwrap().0, JobOutcome::Stale);
    release.notify_one();
    assert_eq!(rx.recv().await.unwrap().0, JobOutcome::Success);
    lane.close(Instant::now() + SECOND).await.expect("drain");
    assert_eq!(logs.count("managed_worker_job_panicked"), 1);
}

#[tokio::test(start_paused = true)]
async fn paid_slot_cleanup_panic_does_not_erase_a_finished_settlement() {
    let (logs, _guard) = Logs::capture();
    let lane = lane(1, 1);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let processing = Processing::default();
    let mut child = job(instant(), &tx, SECOND);
    child.paid_work = Some(chatbot_features::types::PaidWork::new(PanickingPayload));
    assert!(
        lane.submit(&processing, &MessageContext::default(), child)
            .await
    );
    assert_eq!(processing.settled().await, Outcome::Success);
    assert_eq!(rx.try_recv().unwrap().0, JobOutcome::Success);
    lane.close(Instant::now() + SECOND).await.expect("drain");
    assert!(rx.try_recv().is_err());
    assert_eq!(logs.count("managed_worker_job_panicked"), 1);
    assert!(
        logs.field("managed_worker_job_panicked", "panic")
            .contains("panic dropping payload")
    );
}

#[tokio::test(start_paused = true)]
async fn abort_logs_cleanup_panic_once_without_replacing_timeout_or_shutdown() {
    for expected in [JobOutcome::Timeout, JobOutcome::Shutdown] {
        let (logs, _guard) = Logs::capture();
        let lane = lane(1, 4);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (started, running) = tokio::sync::oneshot::channel();
        let run: JobRun = Box::new(move |_| {
            Box::pin(async move {
                let _cleanup = PanicOnAbort;
                started.send(()).expect("signal start");
                std::future::pending::<()>().await;
            })
        });
        assert!(
            lane.submit(
                &Processing::default(),
                &MessageContext::default(),
                job(run, &tx, SECOND)
            )
            .await
        );
        running.await.expect("job started");
        if expected == JobOutcome::Shutdown {
            lane.shut();
        }
        assert_eq!(rx.recv().await.map(|(outcome, _)| outcome), Some(expected));
        assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
        assert!(rx.try_recv().is_err());
        let event = "managed_worker_job_panicked";
        assert_eq!(logs.count(event), 1);
        assert_eq!(logs.field(event, "lane"), "test");
        assert_eq!(logs.field(event, "panic"), "job cleanup exploded");
    }
}

#[tokio::test]
async fn close_cancels_running_job_with_shutdown() {
    let lane = lane(1, 4);
    let gate = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let signal = Arc::clone(&started);
    let waiting = Arc::clone(&gate);
    let run: JobRun = Box::new(move |_| {
        Box::pin(async move {
            signal.notify_one();
            waiting.notified().await;
        })
    });
    assert!(
        lane.submit(
            &Processing::default(),
            &MessageContext::default(),
            job(run, &tx, Duration::ZERO)
        )
        .await
    );
    started.notified().await;
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Shutdown)
    );
}

#[tokio::test(start_paused = true)]
async fn stalled_feedback_releases_the_finalizer_only_after_cancellation() {
    let lane = lane(1, 4);
    let settles = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&settles);
    let child = ChildJob {
        kind: "test",
        timeout: SECOND,
        max_queue_age: Duration::ZERO,
        paid_work: None,
        run: instant(),
        settle: Box::new(move |_, _| {
            Box::pin(async move {
                counted.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<Outcome>().await
            })
        }),
    };
    let processing = Processing::default();
    assert!(
        lane.submit(&processing, &MessageContext::default(), child)
            .await
    );
    let closed = lane.close(Instant::now() + Duration::from_secs(5)).await;
    assert_eq!(closed, Ok(()));
    assert_eq!(processing.settled().await, Outcome::Unknown);
    assert_eq!(settles.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn admission_is_bounded_and_every_job_settles_once() {
    let lane = lane(2, 16);
    let gate = Arc::new(Notify::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (processing, meta) = (Processing::default(), MessageContext::default());
    let started = Instant::now();
    let mut accepted = 0;
    for _ in 0..1000 {
        let submitted = lane.submit(&processing, &meta, job(blocked(&gate), &tx, Duration::ZERO));
        if submitted.await {
            accepted += 1;
        }
    }
    assert!(accepted <= 18, "accepted {accepted}");
    let mut rejected = 0;
    while rejected < 1000 - accepted {
        if let Some((JobOutcome::Rejected, _)) = rx.recv().await {
            rejected += 1;
        }
    }
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
    let shutdown = std::iter::from_fn(|| rx.try_recv().ok()).count();
    assert_eq!(shutdown, accepted);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn invalid_settings_are_refused_with_the_pool_messages() {
    let cases = [
        (
            LaneSettings {
                workers: 0,
                ..settings(1, 1)
            },
            "managed worker pool: workers must be in 1..4096",
        ),
        (
            LaneSettings {
                queue_capacity: 0,
                ..settings(1, 1)
            },
            "managed worker pool: queue size must be in 1..1048576",
        ),
        (
            LaneSettings {
                cleanup_timeout: Duration::ZERO,
                ..settings(1, 1)
            },
            "managed worker pool: finalize timeout must be positive",
        ),
        (
            LaneSettings {
                finalize_concurrency: 0,
                ..settings(1, 1)
            },
            "managed worker pool: finalize concurrency must be in 1..4096",
        ),
        (
            LaneSettings {
                finalize_capacity: 2,
                ..settings(1, 1)
            },
            "managed worker pool: finalize queue size must be in finalize concurrency..1048576",
        ),
    ];
    for (settings, message) in cases {
        let refused = settings
            .validate()
            .err()
            .map(|error: SettingsError| error.to_string());
        assert_eq!(refused.as_deref(), Some(message));
    }
}

#[tokio::test]
async fn quiesced_lane_finishes_running_jobs_and_starts_no_others() {
    let lane = lane(1, 4);
    let (running, gate) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let started = Arc::new(AtomicUsize::new(0));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (processing, meta) = (Processing::default(), MessageContext::default());
    let long = Duration::from_secs(60);
    assert!(
        lane.submit(&processing, &meta, job(entered(&running, &gate), &tx, long))
            .await
    );
    running.notified().await;
    assert!(
        lane.submit(&processing, &meta, job(counted(&started), &tx, SECOND))
            .await
    );
    lane.quiesce();
    assert!(
        lane.submit(&processing, &meta, job(counted(&started), &tx, SECOND))
            .await
    );
    for _ in 0..2 {
        assert_eq!(
            rx.recv().await.map(|(outcome, _)| outcome),
            Some(JobOutcome::Shutdown)
        );
    }
    gate.notify_one();
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Success)
    );
    assert_eq!(started.load(Ordering::SeqCst), 0);
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
}

fn stalled(release: &CancellationToken, settled: &Settled) -> ChildJob {
    let (release, settled) = (release.clone(), settled.clone());
    ChildJob {
        kind: "test",
        timeout: SECOND,
        max_queue_age: Duration::ZERO,
        paid_work: None,
        run: instant(),
        settle: Box::new(move |_, outcome| {
            Box::pin(async move {
                release.cancelled().await;
                settled.send((outcome, Outcome::Unknown)).ok();
                outcome.into()
            })
        }),
    }
}

const LONG: Duration = Duration::from_secs(60);

async fn saturated(settled: &Settled) -> Lane {
    let settings = LaneSettings {
        cleanup_timeout: LONG,
        finalize_concurrency: 1,
        finalize_capacity: 3,
        ..settings(1, 1)
    };
    let lane = Lane::start("test", settings).unwrap_or_else(|error| panic!("{error}"));
    let (running, gate) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (processing, meta) = (Processing::default(), MessageContext::default());
    assert!(
        lane.submit(
            &processing,
            &meta,
            job(entered(&running, &gate), settled, LONG)
        )
        .await
    );
    running.notified().await;
    assert!(
        lane.submit(&processing, &meta, job(blocked(&gate), settled, LONG))
            .await
    );
    lane
}

#[tokio::test(start_paused = true)]
async fn refusals_past_the_finalizer_reservations_settle_before_submit_returns() {
    let release = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let lane = saturated(&tx).await;
    let (processing, meta) = (Processing::default(), MessageContext::default());
    let queue_full = lane.submit(&processing, &meta, stalled(&release, &tx));
    assert_eq!(timeout(SECOND, queue_full).await, Ok(false));
    tokio::time::sleep(Duration::from_millis(1)).await;
    let settled_without_a_permit = lane.submit(&processing, &meta, job(instant(), &tx, LONG));
    assert_eq!(timeout(SECOND, settled_without_a_permit).await, Ok(false));
    assert_eq!(
        rx.try_recv().map(|(outcome, _)| outcome),
        Ok(JobOutcome::Rejected)
    );
    let over_capacity = lane.submit(&processing, &meta, stalled(&release, &tx));
    tokio::pin!(over_capacity);
    assert!(timeout(SECOND, &mut over_capacity).await.is_err());
    release.cancel();
    assert!(!over_capacity.await);
    for _ in 0..2 {
        assert_eq!(
            rx.recv().await.map(|(outcome, _)| outcome),
            Some(JobOutcome::Rejected)
        );
    }
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_settling_job_frees_its_worker_but_holds_its_finalizer_reservation() {
    let settings = LaneSettings {
        cleanup_timeout: LONG,
        finalize_concurrency: 2,
        finalize_capacity: 2,
        ..settings(1, 4)
    };
    let lane = Lane::start("test", settings).unwrap_or_else(|error| panic!("{error}"));
    let release = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (processing, meta) = (Processing::default(), MessageContext::default());
    assert!(
        lane.submit(&processing, &meta, stalled(&release, &tx))
            .await
    );
    let (running, gate) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let next = job(entered(&running, &gate), &tx, LONG);
    assert!(lane.submit(&processing, &meta, next).await);
    assert!(timeout(SECOND, running.notified()).await.is_ok());
    assert!(
        !lane
            .submit(&processing, &meta, job(instant(), &tx, SECOND))
            .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Rejected)
    );
    gate.notify_one();
    release.cancel();
    let settled = [rx.recv().await, rx.recv().await].map(|s| s.map(|(outcome, _)| outcome));
    assert_eq!(settled, [Some(JobOutcome::Success); 2]);
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn settled_queue_full_refusals_return_their_finalizer_reservation() {
    let release = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let lane = saturated(&tx).await;
    let (processing, meta) = (Processing::default(), MessageContext::default());
    assert!(
        !lane
            .submit(&processing, &meta, job(instant(), &tx, LONG))
            .await
    );
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Rejected)
    );
    tokio::time::sleep(Duration::from_millis(1)).await;
    let queue_full = lane.submit(&processing, &meta, stalled(&release, &tx));
    assert_eq!(timeout(SECOND, queue_full).await, Ok(false));
    release.cancel();
    assert_eq!(
        rx.recv().await.map(|(outcome, _)| outcome),
        Some(JobOutcome::Rejected)
    );
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_refused_settle_finishes_after_the_submitting_handler_is_aborted() {
    let lane = Lane::start(
        "test",
        LaneSettings {
            cleanup_timeout: LONG,
            ..settings(1, 4)
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    lane.shut();
    let release = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let processing = Processing::default();
    let (submitter, registered, job) = (lane.clone(), processing.clone(), stalled(&release, &tx));
    let submitting = tokio::spawn(async move {
        submitter
            .submit(&registered, &MessageContext::default(), job)
            .await
    });
    tokio::time::sleep(Duration::from_millis(1)).await;
    submitting.abort();
    assert!(submitting.await.is_err_and(|error| error.is_cancelled()));
    release.cancel();
    assert_eq!(
        timeout(SECOND, rx.recv())
            .await
            .map(|settled| settled.map(|(outcome, _)| outcome)),
        Ok(Some(JobOutcome::Rejected))
    );
    assert_eq!(
        timeout(SECOND, processing.settled()).await,
        Ok(Outcome::Rejected)
    );
    assert_eq!(lane.drained(Instant::now() + SECOND).await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_late_commit_keeps_its_owner_and_concurrency_slot_until_completion() {
    let config = LaneSettings {
        finalize_concurrency: 1,
        finalize_capacity: 2,
        ..settings(1, 4)
    };
    let lane = Lane::start("test", config).unwrap();
    let locker = chatbot_features::userlock::InMemoryLocker::new();
    let lock = locker.acquire("fixture", Duration::ZERO).unwrap().unwrap();
    let (send, wait) = tokio::sync::oneshot::channel();
    let (started, entered) = tokio::sync::oneshot::channel();
    let first = Processing::default();
    let second = Processing::default();
    let meta = MessageContext::default();
    let delayed = delayed_commit(lock, started, wait);
    assert!(lane.submit(&first, &meta, delayed).await);
    entered.await.unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(
        lane.submit(&second, &meta, job(instant(), &tx, SECOND))
            .await
    );
    let first_done = first.settled();
    tokio::pin!(first_done);
    assert!(
        timeout(SECOND + Duration::from_millis(20), &mut first_done)
            .await
            .is_err()
    );
    assert!(locker.is_locked("fixture"));
    assert!(lane.close(Instant::now() + SECOND).await.is_err());
    assert!(rx.try_recv().is_err());
    send.send(()).expect("unblock");
    assert_eq!(first_done.await, Outcome::Success);
    assert!(!locker.is_locked("fixture"));
    assert_eq!(
        timeout(SECOND, rx.recv()).await.expect("second job"),
        Some((JobOutcome::Success, Outcome::Success))
    );
    assert_eq!(second.settled().await, Outcome::Success);
    assert!(lane.drained(Instant::now() + SECOND).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn settle_panics_before_returning_a_future_and_after_timeout_are_both_observed() {
    let lane = Lane::start(
        "test",
        LaneSettings {
            finalize_concurrency: 1,
            finalize_capacity: 1,
            ..settings(1, 1)
        },
    )
    .expect("lane");
    let (tx, _) = mpsc::unbounded_channel();
    for late in [false, true] {
        let processing = Processing::default();
        let mut child = job(instant(), &tx, SECOND);
        child.settle = Box::new(move |_, _| {
            assert!(late, "panic creating settlement");
            Box::pin(late_commit_panic())
        });
        assert!(
            lane.submit(&processing, &MessageContext::default(), child)
                .await
        );
        assert_eq!(processing.settled().await, Outcome::Unknown);
    }
    assert_eq!(lane.close(Instant::now() + SECOND).await, Ok(()));
}

async fn late_commit_panic() -> Outcome {
    Finalization::commit(tokio::time::sleep(SECOND * 2)).await;
    panic!("late panic")
}

fn delayed_commit(
    lock: chatbot_features::userlock::LockGuard,
    started: tokio::sync::oneshot::Sender<()>,
    wait: tokio::sync::oneshot::Receiver<()>,
) -> ChildJob {
    ChildJob {
        kind: "test",
        timeout: SECOND,
        max_queue_age: Duration::ZERO,
        paid_work: None,
        run: instant(),
        settle: Box::new(move |_, _| {
            Box::pin(async move {
                started.send(()).unwrap();
                Finalization::commit(wait).await.unwrap();
                drop(lock);
                Outcome::Success
            })
        }),
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_write_does_not_exempt_the_next_unbounded_wait() {
    let start = Instant::now();
    let work = async {
        Finalization::commit(tokio::time::sleep(SECOND * 2)).await;
        std::future::pending::<Outcome>().await
    };
    let result = timeout(SECOND * 5, Finalization::run(start + SECOND, work)).await;
    assert_eq!(result.expect("bounded after write"), None);
    assert_eq!(start.elapsed(), SECOND * 2);
}

#[tokio::test(start_paused = true)]
async fn overlapping_writes_hold_the_settlement_until_both_return() {
    let start = Instant::now();
    let work = async {
        tokio::join!(
            Finalization::commit(tokio::time::sleep(SECOND)),
            Finalization::commit(tokio::time::sleep(SECOND * 4)),
        );
        Outcome::Success
    };
    let result = Finalization::run(start + SECOND * 2, work).await;
    assert_eq!(result, Some(Outcome::Success));
    assert_eq!(start.elapsed(), SECOND * 4);
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_pending_write_restores_the_original_cleanup_limit() {
    let start = Instant::now();
    let work = async {
        let pending = Finalization::commit(std::future::pending::<()>());
        assert!(timeout(SECOND, pending).await.is_err());
        std::future::pending::<Outcome>().await
    };
    let result = timeout(SECOND * 5, Finalization::run(start + SECOND * 2, work)).await;
    assert_eq!(result.expect("bounded after cancellation"), None);
    assert_eq!(start.elapsed(), SECOND * 2);
}
