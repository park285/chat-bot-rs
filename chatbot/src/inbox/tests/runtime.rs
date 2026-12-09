use std::sync::Arc;
use std::time::Duration;

use iris_client::webhook::{Admission, MessageAdmitter};
use workercontract::AttemptTotals;

use super::{
    Fixture, Handler, Job, Logs, POLICY, Row, STALE, body, gated, message, next, recorder,
    settings, wait_until,
};
use crate::inbox::shared::sample;
use crate::inbox::{Settings, TransitionLabel};
use crate::platform::analytics;
use crate::storage::webhook_inbox::InboxPolicy;

#[tokio::test]
async fn admitted_message_runs_with_its_claimed_identity_and_succeeds() {
    let fixture = Fixture::open().await;
    let (handler, mut jobs) = recorder();
    let running = fixture.start(handler, settings());
    let request = body("hello", "hello");
    let admitted = running
        .inbox
        .admit_message(&message(&request), &request)
        .await
        .expect("admit webhook");
    assert_eq!(admitted, Admission::Accepted);
    let job = next(&mut jobs).await;
    assert_eq!(job.message_id, "message:hello");
    assert_eq!(job.message.json.message_id, "hello");
    assert!(job.timing.started_at >= job.timing.admitted_at);
    fixture.settled("hello", &Row::completed()).await;
    let inbox = running.inbox.clone();
    wait_until("succeeded transition", || {
        inbox.diagnostics().transition(TransitionLabel::Succeeded) == 1
    })
    .await;
    running.close().await;
    let totals = running.inbox.totals();
    assert_eq!(
        (totals.admissions.accepted, totals.attempts.success),
        (1, 1)
    );
    fixture.close().await;
}

#[tokio::test]
async fn panicked_job_is_retried() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    fixture.admit("boom", "boom").await;
    let handler = Handler(|_: Job| async { panic!("boom") });
    let running = fixture.start(handler, settings());
    fixture.settled("boom", &Row::pending(1, "panic")).await;
    running.close().await;
    let panics = logs.lines("managed_worker_job_panicked");
    assert_eq!(panics.len(), 1);
    assert_eq!(
        (panics[0].field("kind"), panics[0].field("panic")),
        ("webhook_inbox", "boom")
    );
    assert_eq!(panics[0].level, tracing::Level::ERROR);
    let attempts = running.inbox.totals().attempts;
    assert_eq!(
        attempts,
        AttemptTotals {
            panic: 1,
            ..AttemptTotals::default()
        }
    );
    fixture.close().await;
}

#[tokio::test]
async fn later_same_lane_job_waits_for_the_first_to_complete() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "lane").await;
    fixture.admit("second", "lane").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(
        handler,
        Settings {
            workers: 2,
            ..settings()
        },
    );
    let (first, release) = next(&mut starts).await;
    assert_eq!(first.message_id, "message:first");
    tokio::time::sleep(Duration::from_millis(30)).await;
    let blocked = fixture.repo.claim(2).await.expect("claim while blocked");
    assert!(blocked.items.is_empty() && blocked.decode_failed_row_ids.is_empty());
    assert_eq!(fixture.row("second").await, Row::pending(0, ""));
    drop(release);
    let (second, release) = next(&mut starts).await;
    assert_eq!(second.message_id, "message:second");
    assert_eq!(fixture.row("first").await, Row::completed());
    drop(release);
    fixture.settled("second", &Row::completed()).await;
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn independent_lanes_start_before_a_blocked_job_completes() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "lane-a").await;
    fixture.admit("second", "lane-b").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(
        handler,
        Settings {
            workers: 2,
            ..settings()
        },
    );
    let (one, release_one) = next(&mut starts).await;
    let (two, release_two) = next(&mut starts).await;
    let mut started = [one.message_id, two.message_id];
    started.sort();
    assert_eq!(started, ["message:first", "message:second"]);
    assert_eq!(fixture.statuses("processing").await, 2);
    drop((release_one, release_two));
    fixture.settled("first", &Row::completed()).await;
    fixture.settled("second", &Row::completed()).await;
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn claims_only_available_local_queue_capacity() {
    let fixture = Fixture::open().await;
    for id in ["one", "two", "three"] {
        fixture.admit(id, id).await;
    }
    let (handler, mut starts) = gated();
    let limits = Settings {
        queue_size: 1,
        claim_batch_size: 3,
        ..settings()
    };
    let running = fixture.start(handler, limits);
    let (_, release) = next(&mut starts).await;
    let inbox = running.inbox.clone();
    wait_until("one buffered item", || {
        inbox.diagnostics().local_buffered_depth == 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(fixture.statuses("processing").await, 2);
    assert_eq!(fixture.statuses("pending").await, 1);
    assert_eq!(running.inbox.executor_snapshot().in_flight, 1);
    assert_eq!(running.inbox.totals().attempts, AttemptTotals::default());
    drop(release);
    for _ in 0..2 {
        drop(next(&mut starts).await);
    }
    for id in ["one", "two", "three"] {
        fixture.settled(id, &Row::completed()).await;
    }
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn queue_sampler_reads_durable_rows_without_local_attempts() {
    let fixture = Fixture::open().await;
    fixture.admit("one", "one").await;
    fixture.admit("two", "two").await;
    let shared = fixture.shared(settings());
    let sampler = tokio::spawn(sample(Arc::clone(&shared)));
    wait_until("sampled backlog", || {
        shared.sampler.latest().depth() == Some(2)
    })
    .await;
    let executor = shared.executor.snapshot(std::time::Instant::now());
    assert_eq!((executor.in_flight, executor.running_workers), (0, 0));
    assert_eq!(shared.diagnostics().local_buffered_depth, 0);
    shared.loops.cancel();
    sampler.await.expect("sampler stops with the loops");
    fixture.close().await;
}

#[tokio::test]
async fn executor_tracks_workers_and_running_attempts() {
    let fixture = Fixture::open().await;
    fixture.admit("busy", "busy").await;
    let (handler, mut starts) = gated();
    let running = fixture.start(
        handler,
        Settings {
            workers: 3,
            ..settings()
        },
    );
    let (_, release) = next(&mut starts).await;
    let executor = running.inbox.executor_snapshot();
    assert_eq!((executor.running_workers, executor.in_flight), (3, 1));
    drop(release);
    fixture.settled("busy", &Row::completed()).await;
    let inbox = running.inbox.clone();
    wait_until("attempt ended", || inbox.executor_snapshot().in_flight == 0).await;
    running.close().await;
    assert_eq!(running.inbox.executor_snapshot().running_workers, 0);
    fixture.close().await;
}

#[tokio::test]
async fn crashed_claim_past_queue_age_is_redacted_without_running() {
    let policy = InboxPolicy {
        lease: Duration::from_secs(1),
        ..POLICY
    };
    let fixture = Fixture::with_policy(policy).await;
    fixture.admit("crash-recovery", "crash-recovery").await;
    fixture.claim_one().await;
    fixture
        .backdate("crash-recovery", "created_at", Duration::from_secs(2))
        .await;
    fixture
        .backdate("crash-recovery", "lease_until", Duration::from_secs(2))
        .await;
    let (handler, mut jobs) = recorder();
    let limits = Settings {
        max_queue_age: Duration::from_millis(100),
        job_timeout: Duration::from_millis(100),
        cleanup_timeout: Duration::from_millis(50),
        ..settings()
    };
    let running = fixture.start(handler, limits);
    let inbox = running.inbox.clone();
    wait_until("stale transition", || {
        inbox.diagnostics().transition(TransitionLabel::Stale) == 1
    })
    .await;
    running.close().await;
    let row = fixture.row("crash-recovery").await;
    assert_eq!(
        (row.status.as_str(), row.terminal_reason.as_deref()),
        ("completed", Some(STALE))
    );
    assert!(
        jobs.try_recv().is_err(),
        "a webhook past its queue age was reprocessed"
    );
    assert_eq!(fixture.payload("crash-recovery").await, "{}");
    fixture.close().await;
}

#[tokio::test]
async fn queued_item_past_its_queue_age_is_discarded_without_running() {
    let fixture = Fixture::open().await;
    fixture.admit("first", "first").await;
    fixture
        .postdate("first", "created_at", Duration::from_hours(1))
        .await;
    let (handler, mut starts) = gated();
    let limits = Settings {
        max_queue_age: Duration::from_secs(1),
        ..settings()
    };
    let running = fixture.start(handler, limits);
    let (started, release) = next(&mut starts).await;
    assert_eq!(started.message_id, "message:first");
    fixture.admit("second", "second").await;
    fixture.settled("second", &Row::stale(1)).await;
    drop(release);
    fixture.settled("first", &Row::completed()).await;
    running.close().await;
    assert_eq!(
        fixture.observed.outcomes(),
        vec![Some(analytics::Outcome::Succeeded)]
    );
    assert!(
        starts.try_recv().is_err(),
        "the expired item reached the handler"
    );
    let totals = running.inbox.totals();
    assert_eq!((totals.discarded.stale, totals.attempts.success), (1, 1));
    let diagnostics = running.inbox.diagnostics();
    assert_eq!(diagnostics.transition(TransitionLabel::Stale), 1);
    assert_eq!(super::settlements(&diagnostics), 2);
    fixture.close().await;
}
