use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::super::background::BackgroundLoop;
use super::super::close::{Budgets, Plan, Step, StepFuture};

type Journal = Arc<Mutex<Vec<&'static str>>>;

fn entries(journal: &Journal) -> Vec<&'static str> {
    journal
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn recording(journal: &Journal, name: &'static str) -> Step {
    let journal = Arc::clone(journal);
    Step::new(name, move |_| {
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
        Box::pin(async { Ok(()) }) as StepFuture
    })
}

fn blocking(journal: &Journal, name: &'static str, release: &Arc<Notify>) -> Step {
    let (journal, release) = (Arc::clone(journal), Arc::clone(release));
    Step::new(name, move |deadline| {
        let (journal, release) = (Arc::clone(&journal), Arc::clone(&release));
        Box::pin(async move {
            tokio::time::timeout_at(deadline, release.notified()).await?;
            journal
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(name);
            Ok(())
        })
    })
}

fn plan(journal: &Journal, workers: Vec<Step>, loops: Vec<Arc<BackgroundLoop>>) -> Plan {
    Plan {
        ingress: vec![recording(journal, "h3 ingress")],
        admission: vec![recording(journal, "webhook admission")],
        profile: Vec::new(),
        loops,
        quiesce: None,
        release_buffered: None,
        workers,
        outputs: Vec::new(),
        resources: vec![
            recording(journal, "iris client"),
            recording(journal, "state database"),
        ],
        budgets: Budgets {
            http: Duration::from_millis(20),
            workers: Duration::from_millis(20),
        },
        runtime: CancellationToken::new(),
    }
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[tokio::test]
async fn close_runs_stages_in_order_and_cancels_runtime_work() {
    let journal = Journal::default();
    let plan = plan(
        &journal,
        vec![
            recording(&journal, "webhook inbox"),
            recording(&journal, "analytics writer"),
        ],
        Vec::new(),
    );
    plan.close(far()).await.expect("close");
    assert_eq!(
        entries(&journal),
        [
            "h3 ingress",
            "webhook admission",
            "webhook inbox",
            "analytics writer",
            "iris client",
            "state database"
        ]
    );
    assert!(plan.runtime.is_cancelled());
    plan.close(far()).await.expect("second close");
    assert_eq!(entries(&journal).len(), 6);
}

#[tokio::test]
async fn close_cancels_every_loop_before_waiting_on_any() {
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let parent = CancellationToken::new();
    let stubborn = Arc::clone(&release);
    let stuck = BackgroundLoop::start(&parent, "state_expiry", |_cancel| async move {
        stubborn.notified().await;
    });
    let healthy_journal = Arc::clone(&journal);
    let healthy = BackgroundLoop::start(&parent, "usage_prune", |cancel| async move {
        cancel.cancelled().await;
        healthy_journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push("usage_prune stopped");
    });
    let plan = plan(
        &journal,
        Vec::new(),
        vec![Arc::new(stuck), Arc::new(healthy)],
    );
    let error = plan.close(far()).await.expect_err("stuck loop deadline");
    assert_eq!(
        error
            .failures()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["stop state_expiry: deadline exceeded"]
    );
    assert!(entries(&journal).contains(&"usage_prune stopped"));
}

#[tokio::test]
async fn close_closes_resources_once_an_aborted_loop_has_ended() {
    let journal = Journal::default();
    let parent = CancellationToken::new();
    let background = BackgroundLoop::start(&parent, "state_expiry", |_cancel| {
        std::future::pending::<()>()
    });
    let plan = plan(&journal, Vec::new(), vec![Arc::new(background)]);
    let error = plan.close(far()).await.expect_err("loop deadline");
    assert_eq!(
        error
            .failures()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["stop state_expiry: deadline exceeded"]
    );
    assert!(entries(&journal).ends_with(&["iris client", "state database"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_retains_shared_resources_while_a_loop_keeps_running() {
    let journal = Journal::default();
    let released = Arc::new(AtomicBool::new(false));
    let parent = CancellationToken::new();
    let stubborn = Arc::clone(&released);
    let background = BackgroundLoop::start(&parent, "state_expiry", |_cancel| async move {
        while !stubborn.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let plan = plan(&journal, Vec::new(), vec![Arc::new(background)]);
    let error = plan.close(far()).await.expect_err("loop deadline");
    assert_eq!(
        error
            .failures()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["stop state_expiry: deadline exceeded"]
    );
    assert!(!entries(&journal).contains(&"state database"));
    released.store(true, Ordering::Release);
    plan.close(far()).await.expect("retry closes resources");
    assert!(entries(&journal).ends_with(&["iris client", "state database"]));
}

#[tokio::test]
async fn close_retains_worker_dependencies_until_workers_drain() {
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let workers = vec![blocking(&journal, "bot", &release)];
    let plan = plan(&journal, workers, Vec::new());
    let error = plan.close(far()).await.expect_err("worker drain deadline");
    assert!(
        error.to_string().contains("stop workers: close bot:")
            && error.to_string().contains("deadline exceeded"),
        "{error}"
    );
    assert!(!entries(&journal).contains(&"iris client"));
    release.notify_one();
    plan.close(far()).await.expect("retry drains");
    assert!(entries(&journal).ends_with(&["bot", "iris client", "state database"]));
}

#[tokio::test]
async fn background_loop_stop_reports_its_name_and_survives_panics() {
    let parent = CancellationToken::new();
    let panicking = BackgroundLoop::start(&parent, "ready_cache_warmer", |_cancel| async {
        panic!("warm failed");
    });
    panicking
        .stop(far())
        .await
        .expect("panicked loop is stopped");
    let cooperative = BackgroundLoop::start(&parent, "analytics_prune_loop", |cancel| async move {
        cancel.cancelled().await;
    });
    parent.cancel();
    cooperative.stop(far()).await.expect("cancelled loop stops");
}

#[tokio::test]
async fn background_loop_timeout_aborts_the_stuck_loop() {
    let parent = CancellationToken::new();
    let dropped = CancellationToken::new();
    let guard = dropped.clone().drop_guard();
    let failed = CancellationToken::new();
    let stuck = BackgroundLoop::start_observed(
        &parent,
        "ready_cache_warmer",
        Some(failed.clone()),
        |_cancel| async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        },
    );
    stuck
        .stop(Instant::now())
        .await
        .expect_err("deadline passed");
    tokio::time::timeout(Duration::from_secs(1), dropped.cancelled())
        .await
        .expect("stuck loop is aborted");
    stuck.stop(far()).await.expect("aborted loop is reaped");
    assert!(!failed.is_cancelled());
}

#[tokio::test]
async fn cancelled_ended_preserves_the_stuck_loop_until_aborted() {
    let parent = CancellationToken::new();
    let dropped = CancellationToken::new();
    let guard = dropped.clone().drop_guard();
    let stuck = BackgroundLoop::start(&parent, "state_expiry", |_cancel| async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(20), stuck.ended(far()))
            .await
            .is_err()
    );
    assert!(!stuck.ended(Instant::now()).await);
    stuck
        .stop(Instant::now())
        .await
        .expect_err("deadline passed");
    tokio::time::timeout(Duration::from_secs(1), dropped.cancelled())
        .await
        .expect("stuck loop is aborted after cancelled ended");
    stuck.stop(far()).await.expect("aborted loop is reaped");
}

#[tokio::test(start_paused = true)]
async fn concurrent_deadlines_do_not_duplicate_a_close_or_lose_the_running_task() {
    use std::sync::atomic::AtomicUsize;
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let count = Arc::new(AtomicUsize::new(0));
    let held_release = Arc::clone(&release);
    let held_started = Arc::clone(&started);
    let held_count = Arc::clone(&count);
    let step = Step::new("held writer", move |_| {
        held_count.fetch_add(1, Ordering::SeqCst);
        held_started.notify_one();
        let release = Arc::clone(&held_release);
        Box::pin(async move {
            release.notified().await;
            Ok(())
        })
    });
    let plan = Arc::new(plan(&journal, vec![step], Vec::new()));
    let target = Arc::clone(&plan);
    let attempt = tokio::spawn(async move { target.close(far()).await });
    started.notified().await;
    assert!(
        plan.close(Instant::now() + Duration::from_millis(2))
            .await
            .is_err()
    );
    assert!(attempt.await.expect("first").is_err());
    assert!(!entries(&journal).contains(&"iris client"));
    release.notify_one();
    let (a, b) = tokio::join!(plan.close(far()), plan.close(far()));
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        entries(&journal),
        [
            "h3 ingress",
            "webhook admission",
            "iris client",
            "state database"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn late_quiesce_confirmation_waits_for_a_fresh_deadline_before_draining() {
    let journal = Journal::default();
    let mut plan = plan(&journal, vec![recording(&journal, "inbox")], Vec::new());
    plan.ingress.clear();
    plan.admission.clear();
    plan.quiesce = Some(recording(&journal, "quiesce"));
    let mut close = std::pin::pin!(plan.close(far()));
    tokio::select! {
        biased;
        result = &mut close => panic!("quiesce should be pending: {result:?}"),
        () = std::future::ready(()) => {}
    }
    let mut concurrent = std::pin::pin!(plan.close(far()));
    tokio::select! {
        biased;
        result = &mut concurrent => panic!("fence is still owned: {result:?}"),
        () = std::future::ready(()) => {}
    }
    tokio::time::advance(plan.budgets.workers).await;
    assert_eq!(entries(&journal), ["quiesce"]);
    let error = close.await.expect_err("confirmation exceeded the budget");
    concurrent
        .await
        .expect_err("cached result observed at expiry");
    assert!(
        error
            .to_string()
            .contains("close quiesce: deadline exceeded")
    );
    tokio::task::yield_now().await;
    assert_eq!(entries(&journal), ["quiesce"]);
    tokio::try_join!(plan.close(far()), plan.close(far())).expect("drain after confirmation");
    assert_eq!(
        entries(&journal),
        ["quiesce", "inbox", "iris client", "state database"]
    );
}

#[tokio::test(start_paused = true)]
async fn an_unfinished_quiesce_blocks_the_inbox_until_the_next_close_joins_it() {
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let mut plan = plan(
        &journal,
        vec![
            recording(&journal, "webhook inbox"),
            recording(&journal, "child"),
        ],
        Vec::new(),
    );
    plan.quiesce = Some(forced_step(&release));
    let error = plan.close(far()).await.expect_err("quiesce timeout");
    assert!(
        error.to_string().contains("forced: deadline exceeded"),
        "{error}"
    );
    tokio::task::yield_now().await;
    assert_eq!(entries(&journal), ["h3 ingress", "webhook admission"]);
    release.notify_one();
    plan.close(far()).await.expect("join the original stop");
    assert!(entries(&journal).ends_with(&[
        "webhook inbox",
        "child",
        "iris client",
        "state database"
    ]));
}

#[tokio::test(start_paused = true)]
async fn spent_worker_budget_still_stops_children_and_tracks_settlement_before_clients() {
    use chatbot_features::types::{JobOutcome, MessageContext};
    use chatbot_inbox::{Outcome, Processing};

    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let lane = child_lane();
    let (tx, started) = tokio::sync::oneshot::channel();
    let (done, finished) = tokio::sync::oneshot::channel();
    let processing = Processing::default();
    let child = blocked_child(tx, done);
    assert!(
        lane.submit(&processing, &MessageContext::default(), child)
            .await
    );
    started.await.expect("running");
    let quiesce = Step::new("quiesce", {
        let lane = lane.clone();
        move |_| {
            lane.quiesce();
            Box::pin(std::future::ready(Ok(())))
        }
    });
    let workers = vec![
        blocking(&journal, "held parent", &release),
        Step::new("child", move |deadline| {
            let lane = lane.clone();
            Box::pin(async move { lane.close(deadline).await.map_err(lane_timeout) })
        }),
    ];
    let mut plan = plan(&journal, workers, Vec::new());
    plan.quiesce = Some(quiesce);
    plan.outputs.push(recording(&journal, "analytics"));
    assert!(plan.close(far()).await.is_err());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), finished)
            .await
            .expect("stop signal")
            .expect("settled"),
        JobOutcome::Shutdown
    );
    assert_eq!(processing.settled().await, Outcome::Shutdown);
    assert!(!entries(&journal).contains(&"analytics"));
    assert!(!entries(&journal).contains(&"iris client"));
    release.notify_one();
    plan.close(far()).await.expect("retry");
    let calls = entries(&journal);
    assert_eq!(calls.iter().filter(|name| **name == "analytics").count(), 1);
    assert!(calls.ends_with(&["iris client", "state database"]));
}

fn blocked_child(
    started: tokio::sync::oneshot::Sender<()>,
    done: tokio::sync::oneshot::Sender<chatbot_features::types::JobOutcome>,
) -> chatbot_features::types::ChildJob {
    chatbot_features::types::ChildJob {
        kind: "child",
        timeout: Duration::from_secs(60),
        max_queue_age: Duration::ZERO,
        paid_work: None,
        run: Box::new(move |_| {
            Box::pin(async move {
                started.send(()).expect("run");
                std::future::pending::<()>().await;
            })
        }),
        settle: Box::new(move |_, outcome| {
            Box::pin(async move {
                done.send(outcome).expect("settle");
                outcome.into()
            })
        }),
    }
}

fn lane_timeout(error: chatbot_service::lane::CloseError) -> super::super::close::StepError {
    std::io::Error::new(std::io::ErrorKind::TimedOut, error).into()
}

fn child_lane() -> chatbot_service::lane::Lane {
    use chatbot_service::lane::{Lane, LaneSettings};
    Lane::start(
        "child",
        LaneSettings {
            workers: 1,
            queue_capacity: 1,
            cleanup_timeout: Duration::from_secs(1),
            finalize_concurrency: 1,
            finalize_capacity: 1,
        },
    )
    .expect("lane")
}

#[tokio::test(start_paused = true)]
async fn a_late_child_must_finish_before_outputs_can_close_on_a_retry() {
    let journal = Journal::default();
    let release_parent = Arc::new(Notify::new());
    let release_child = Arc::new(Notify::new());
    let tasks = tokio_util::task::TaskTracker::new();
    let tracker = tasks.clone();
    let parent = Arc::clone(&release_parent);
    let child = Arc::clone(&release_child);
    let parent = Step::new("dispatch", move |_| {
        let parent = parent.clone();
        let child = child.clone();
        let tracker = tracker.clone();
        Box::pin(async move {
            parent.notified().await;
            tracker.spawn(child.notified_owned());
            Ok(())
        })
    });
    let mut plan = plan(&journal, vec![parent], Vec::new());
    plan.outputs = vec![
        Step::new("settlements", move |_| {
            tasks.close();
            let tracker = tasks.clone();
            Box::pin(async move {
                tracker.wait().await;
                Ok(())
            })
        }),
        recording(&journal, "writer"),
    ];
    assert!(plan.close(far()).await.is_err());
    release_parent.notify_one();
    assert!(plan.close(far()).await.is_err());
    assert!(!entries(&journal).contains(&"writer"));
    assert!(!entries(&journal).contains(&"state database"));
    release_child.notify_one();
    plan.close(far()).await.expect("drained");
    assert!(entries(&journal).ends_with(&["writer", "iris client", "state database"]));
}

#[tokio::test(start_paused = true)]
async fn a_late_panic_or_failure_is_not_erased_by_a_no_op_second_close() {
    for panic in [true, false] {
        let journal = Journal::default();
        let release = Arc::new(Notify::new());
        let worker = delayed_failure(&release, panic);
        let plan = plan(&journal, vec![worker], Vec::new());
        assert!(plan.close(far()).await.is_err());
        release.notify_one();
        let failure = plan
            .close(far())
            .await
            .expect_err("surface original failure");
        assert!(failure.to_string().contains("delayed failure"), "{failure}");
        assert!(!entries(&journal).contains(&"state database"));
        plan.close(far()).await.expect("subsequent retry");
    }
}

#[tokio::test(start_paused = true)]
async fn successful_child_drain_before_parent_exit_is_checked_again_after_exit() {
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let workers = vec![
        blocking(&journal, "dispatch", &release),
        recording(&journal, "drain"),
    ];
    let plan = plan(&journal, workers, Vec::new());
    assert!(plan.close(far()).await.is_err());
    tokio::task::yield_now().await;
    assert!(entries(&journal).contains(&"drain"));
    release.notify_one();
    plan.close(far()).await.expect("drained");
    assert!(entries(&journal).ends_with(&["dispatch", "drain", "iris client", "state database"]));
}

fn delayed_failure(release: &Arc<Notify>, panic: bool) -> Step {
    let first = Arc::new(AtomicBool::new(true));
    let release = Arc::clone(release);
    Step::new("pending", move |_| {
        let first = first.swap(false, Ordering::SeqCst);
        let release = release.clone();
        Box::pin(async move {
            if first {
                release.notified().await;
                assert!(!panic, "delayed failure");
                return Err("delayed failure".into());
            }
            Ok(())
        })
    })
}

#[tokio::test(start_paused = true)]
async fn worker_drain_keeps_late_ingress_and_admission_failures_alongside_their_timeouts() {
    let journal = Journal::default();
    let ingress = Arc::new(Notify::new());
    let admission = Arc::new(Notify::new());
    let slow = delayed_failure(&ingress, true);
    let refused = delayed_failure(&admission, false);
    let worker = Step::new("worker", move |_| {
        ingress.notify_one();
        admission.notify_one();
        Box::pin(std::future::ready(Ok(())))
    });
    let mut plan = plan(&journal, vec![worker], Vec::new());
    plan.ingress = vec![slow];
    plan.admission = vec![refused];
    plan.outputs.push(recording(&journal, "flush"));

    let error = plan.close(far()).await.expect_err("late failures");
    assert_eq!(error.failures().len(), 4, "{error}");
    for (index, stage) in ["stop ingress", "stop webhook admission"]
        .iter()
        .enumerate()
    {
        let timeout = &error.failures()[index];
        assert_eq!(
            timeout.to_string(),
            format!("{stage}: close pending: deadline exceeded")
        );
        let late = error.failures()[index + 2].to_string();
        assert!(
            late.starts_with(&format!("{stage}: close pending: ")),
            "{late}"
        );
        assert!(late.contains("delayed failure"), "{late}");
    }
    assert_eq!(entries(&journal), Vec::<&str>::new());
    plan.close(far()).await.expect("subsequent retry");
    assert_eq!(
        entries(&journal),
        ["flush", "iris client", "state database"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_still_running_ingress_step_reports_its_deadline_only_once() {
    let journal = Journal::default();
    let release = Arc::new(Notify::new());
    let mut plan = plan(&journal, Vec::new(), Vec::new());
    plan.ingress = vec![forced_step(&release)];
    plan.admission.clear();
    plan.outputs.push(recording(&journal, "flush"));
    let error = plan.close(far()).await.expect_err("still pending");
    assert_eq!(error.failures().len(), 1, "{error}");
    assert!(error.to_string().contains("forced: deadline exceeded"));
    assert_eq!(entries(&journal), Vec::<&str>::new());
    release.notify_one();
    plan.close(far()).await.expect("drained");
    assert_eq!(
        entries(&journal),
        ["flush", "iris client", "state database"]
    );
}

#[tokio::test(start_paused = true)]
async fn forced_ingress_finishing_during_worker_drain_still_allows_a_flush() {
    for admission in [false, true] {
        let journal = Journal::default();
        let release = Arc::new(Notify::new());
        let slow = forced_step(&release);
        let worker = Step::new("worker", move |_| {
            release.notify_one();
            Box::pin(std::future::ready(Ok(())))
        });
        let mut plan = plan(&journal, vec![worker], Vec::new());
        if admission {
            plan.admission = vec![slow];
        } else {
            plan.ingress = vec![slow];
        }
        plan.outputs.push(recording(&journal, "flush"));
        let error = plan.close(far()).await.expect_err("original timeout");
        assert!(error.to_string().contains("forced: deadline exceeded"));
        assert!(entries(&journal).ends_with(&["flush", "iris client", "state database"]));
    }
}

#[tokio::test(start_paused = true)]
async fn a_finished_provisional_child_at_the_deadline_does_not_authorize_flushing() {
    let journal = Journal::default();
    let gate = Arc::new(Notify::new());
    let stop = Arc::clone(&gate);
    let parent = Step::new("parent", move |_| {
        let stop = Arc::clone(&stop);
        Box::pin(async move {
            stop.notified().await;
            Ok(())
        })
    });
    let child = recording(&journal, "child");
    let mut plan = plan(&journal, vec![parent, child], Vec::new());
    let flushed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&flushed);
    plan.outputs.push(Step::new("flush", move |_| {
        flag.store(true, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(())))
    }));
    plan.close(far()).await.expect_err("hold parent");
    gate.notify_one();
    tokio::task::yield_now().await;
    assert!(entries(&journal).contains(&"child"));
    plan.close(Instant::now())
        .await
        .expect_err("no time to recheck");
    assert!(!flushed.load(Ordering::SeqCst));
    plan.close(far()).await.expect("rechecked");
    assert!(flushed.load(Ordering::SeqCst));
    assert_eq!(
        entries(&journal)
            .iter()
            .filter(|&&name| name == "child")
            .count(),
        2
    );
}

#[tokio::test(start_paused = true)]
async fn reaping_a_late_metrics_timeout_uses_the_new_close_budget() {
    let journal = Journal::default();
    let first = Arc::new(AtomicBool::new(true));
    let gate = Arc::new(Notify::new());
    let stop = Arc::clone(&gate);
    let pending = Step::new("metrics", move |_| {
        if !first.swap(false, Ordering::SeqCst) {
            return Box::pin(std::future::ready(Ok(())));
        }
        let stop = Arc::clone(&stop);
        Box::pin(async move {
            stop.notified().await;
            Err(super::super::listener::ShutdownError::Deadline.into())
        })
    });
    let mut plan = plan(&journal, Vec::new(), Vec::new());
    plan.resources = vec![pending];
    plan.close(far()).await.expect_err("outer deadline");
    gate.notify_one();
    plan.close(far()).await.expect("rechecks listener");
}

fn forced_step(gate: &Arc<Notify>) -> Step {
    let release = Arc::clone(gate);
    Step::new("forced", move |_| {
        let eventual = Arc::clone(&release);
        Box::pin(async move {
            eventual.notified().await;
            Ok(())
        })
    })
}

#[tokio::test(start_paused = true)]
async fn non_http_resources_use_the_remaining_close_deadline_not_the_request_grace() {
    let journal = Journal::default();
    let mut plan = plan(&journal, Vec::new(), Vec::new());
    let wait = plan.budgets.http * 3;
    let database = Step::new("state database", move |_| {
        Box::pin(async move {
            tokio::time::sleep(wait).await;
            Ok(())
        })
    });
    plan.resources = vec![database, recording(&journal, "client")];
    plan.close(far()).await.expect("remaining time");
    assert!(entries(&journal).ends_with(&["client"]));
}
