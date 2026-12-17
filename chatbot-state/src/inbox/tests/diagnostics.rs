use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;

use super::{Fixture, Handler, Job, Logs, Row, body, message, recorder, settings, wait_until};
use crate::inbox::diagnostics::BacklogSchedule;
use crate::inbox::maintain::Cleaner;
use crate::inbox::{Outcome, Settings, TransitionLabel};
use crate::storage::statedb::unix_ms;
use crate::storage::webhook_inbox::{DeadReason, Settlement};

const EXPIRE_SQL: &str =
    "UPDATE iris_webhook_inbox SET lease_until = ?1 WHERE status = 'processing'";
const EXHAUST_SQL: &str = "UPDATE iris_webhook_inbox SET attempts = 3 WHERE message_id = ?1";
const RESOLVE_SQL: &str = "UPDATE chatbot_webhook_inbox_metadata SET resolved_at = ?1, resolved_by = 'operator', resolution_disposition = 'closed_without_replay' WHERE inbox_id = ?2";
const JUST_BEFORE_ACTIVE: Duration = Duration::from_nanos(4_999_999_999);
const JUST_BEFORE_TERMINAL: Duration = Duration::from_nanos(59_999_999_999);

fn reads(schedule: &mut BacklogSchedule, start: Instant, offsets: &[Duration]) -> (usize, usize) {
    let mut active = 0;
    let mut terminal = 0;
    for offset in offsets {
        let now = start + *offset;
        if schedule.active_due(now) {
            active += 1;
        }
        if schedule.terminal_due(now) {
            schedule.terminal_refreshed(now);
            terminal += 1;
        }
    }
    (active, terminal)
}

#[test]
fn backlog_refreshes_at_a_bounded_cadence() {
    let offsets = [Duration::ZERO, JUST_BEFORE_ACTIVE, Duration::from_secs(5)];
    assert_eq!(
        reads(&mut BacklogSchedule::default(), Instant::now(), &offsets),
        (2, 1)
    );
}

#[test]
fn active_and_terminal_backlogs_refresh_independently() {
    let offsets = [0, 4, 5, 59, 60].map(Duration::from_secs);
    assert_eq!(
        reads(&mut BacklogSchedule::default(), Instant::now(), &offsets),
        (3, 2)
    );
    let offsets = [Duration::ZERO, JUST_BEFORE_TERMINAL, Duration::from_mins(1)];
    assert_eq!(
        reads(&mut BacklogSchedule::default(), Instant::now(), &offsets).1,
        2
    );
}

#[test]
fn failed_terminal_snapshot_retries_without_refreshing_success_early() {
    let mut schedule = BacklogSchedule::default();
    let start = Instant::now();
    assert!(schedule.terminal_due(start));
    assert!(!schedule.terminal_due(start + JUST_BEFORE_ACTIVE));
    let retried = start + Duration::from_secs(5);
    assert!(schedule.terminal_due(retried));
    schedule.terminal_refreshed(retried);
    assert!(!schedule.terminal_due(retried + JUST_BEFORE_TERMINAL));
    assert!(schedule.terminal_due(retried + Duration::from_mins(1)));
}

async fn reported(
    fixture: &Fixture,
    outcome: Outcome,
    limits: Settings,
) -> crate::inbox::Diagnostics {
    fixture.admit("dead", "dead").await;
    let handler = Handler(move |job: Job| {
        job.processing.report(outcome);
        std::future::ready(())
    });
    let running = fixture.start(handler, limits);
    let inbox = running.inbox.clone();
    wait_until("dead transition", || {
        inbox.diagnostics().transition(TransitionLabel::Dead) == 1
    })
    .await;
    running.close().await;
    running.inbox.diagnostics()
}

#[tokio::test]
async fn permanent_failure_counts_as_a_dead_letter() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    let diagnostics = reported(&fixture, Outcome::Permanent, settings()).await;
    assert_eq!(diagnostics.dead_reason(DeadReason::Permanent), 1);
    assert_eq!(fixture.row("dead").await, Row::dead("permanent"));
    let dead = logs.lines("webhook_inbox_dead_letter");
    assert_eq!(dead.len(), 1);
    assert_eq!(
        (dead[0].field("reason"), dead[0].field("attempts")),
        ("permanent", "1")
    );
    assert_eq!(dead[0].level, tracing::Level::WARN);
    fixture.close().await;
}

#[tokio::test]
async fn max_attempt_exhaustion_counts_as_a_dead_letter() {
    let fixture = Fixture::open().await;
    let limits = Settings {
        max_attempts: 1,
        ..settings()
    };
    let diagnostics = reported(&fixture, Outcome::Failed, limits).await;
    assert_eq!(diagnostics.dead_reason(DeadReason::MaxAttempts), 1);
    assert_eq!(diagnostics.transition(TransitionLabel::Retry), 0);
    assert_eq!(fixture.row("dead").await, Row::dead("failed"));
    fixture.close().await;
}

#[tokio::test]
async fn payload_decode_failure_counts_as_a_dead_letter() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    let broken = message(&body("broken", "broken"));
    fixture
        .repo
        .admit(&broken, &Bytes::from_static(b"{}"), None)
        .await
        .expect("admit broken payload");
    let (handler, mut jobs) = recorder();
    let running = fixture.start(handler, settings());
    let inbox = running.inbox.clone();
    wait_until("decode dead letter", || {
        inbox.diagnostics().dead_reason(DeadReason::DecodeFailure) == 1
    })
    .await;
    running.close().await;
    assert!(jobs.try_recv().is_err());
    assert_eq!(
        running
            .inbox
            .diagnostics()
            .transition(TransitionLabel::Dead),
        1
    );
    let dead = logs.lines("webhook_inbox_dead_letter");
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].field("reason"), "decode_failure");
    assert_ne!(dead[0].field("inbox_id"), "");
    fixture.close().await;
}

async fn expired_claims(fixture: &Fixture, ids: &[&str]) {
    for id in ids {
        fixture.admit(id, id).await;
    }
    let claimed = fixture.repo.claim(ids.len()).await.expect("claim rows");
    assert_eq!(claimed.items.len(), ids.len());
    let past = unix_ms(SystemTime::now() - Duration::from_mins(1));
    fixture
        .state
        .exec(EXPIRE_SQL, vec![Value::Integer(past)])
        .await
        .expect("expire leases");
}

#[tokio::test]
async fn lease_recovery_counts_dead_letters_and_retries() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    expired_claims(&fixture, &["a", "b", "c"]).await;
    let exhausted = vec![super::text("message:c")];
    fixture
        .state
        .exec(EXHAUST_SQL, exhausted)
        .await
        .expect("exhaust attempts");
    let shared = fixture.shared(settings());
    shared
        .clean(
            Cleaner::LeaseRecovery,
            SystemTime::now(),
            Duration::from_secs(1),
        )
        .await;
    let diagnostics = shared.diagnostics();
    assert_eq!(diagnostics.transition(TransitionLabel::Retry), 2);
    assert_eq!(diagnostics.transition(TransitionLabel::Dead), 1);
    assert_eq!(diagnostics.dead_reason(DeadReason::MaxAttempts), 1);
    let dead = logs.lines("webhook_inbox_dead_letter");
    assert_eq!(dead.len(), 1);
    let fields = (
        dead[0].field("reason"),
        dead[0].field("source"),
        dead[0].field("rows"),
    );
    assert_eq!(fields, ("max_attempts", "lease_recovery", "1"));
    fixture.close().await;
}

fn recovered_dead_letters(logs: &Logs) -> Vec<[String; 3]> {
    logs.lines("webhook_inbox_dead_letter")
        .iter()
        .map(|line| {
            [
                line.field("reason"),
                line.field("source"),
                line.field("rows"),
            ]
            .map(str::to_owned)
        })
        .collect()
}

#[tokio::test]
async fn lease_recovery_separates_unknown_and_completed_draws() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    expired_claims(&fixture, &["retry", "started", "handed", "exhausted"]).await;
    fixture.draws.record("started", "provider_started");
    fixture.draws.record("handed", "handoff_completed");
    let exhausted = vec![super::text("message:exhausted")];
    fixture
        .state
        .exec(EXHAUST_SQL, exhausted)
        .await
        .expect("exhaust attempts");
    let shared = fixture.shared(settings());
    shared
        .clean(
            Cleaner::LeaseRecovery,
            SystemTime::now(),
            Duration::from_secs(1),
        )
        .await;
    let diagnostics = shared.diagnostics();
    let labels = [
        TransitionLabel::Retry,
        TransitionLabel::Dead,
        TransitionLabel::Succeeded,
    ];
    assert_eq!(labels.map(|label| diagnostics.transition(label)), [1, 2, 1]);
    let reasons = [DeadReason::MaxAttempts, DeadReason::OutcomeUnknown];
    assert_eq!(
        reasons.map(|reason| diagnostics.dead_reason(reason)),
        [1, 1]
    );
    assert_eq!(
        recovered_dead_letters(&logs),
        [
            ["max_attempts", "lease_recovery", "1"],
            ["outcome_unknown", "lease_recovery", "1"]
        ]
    );
    fixture.close().await;
}

async fn dead_letter(fixture: &Fixture, id: &str) -> i64 {
    fixture.admit(id, id).await;
    let item = fixture.claim_one().await;
    let dead = Settlement::Retry {
        detail: "permanent",
        available_at: SystemTime::now(),
        max_attempts: 3,
        terminal: Some(DeadReason::Permanent),
    };
    fixture
        .repo
        .settle(&item, dead, None)
        .await
        .expect("dead letter row");
    item.id
}

async fn scheduled_retry(fixture: &Fixture, id: &str) {
    fixture.admit(id, id).await;
    let item = fixture.claim_one().await;
    let retry = Settlement::Retry {
        detail: "failed",
        available_at: SystemTime::now() + Duration::from_hours(1),
        max_attempts: 3,
        terminal: None,
    };
    fixture
        .repo
        .settle(&item, retry, None)
        .await
        .expect("retry row");
    fixture
        .backdate(id, "created_at", Duration::from_hours(2))
        .await;
}

#[tokio::test]
async fn backlog_refresh_reads_durable_gauges_at_their_cadence() {
    let fixture = Fixture::open().await;
    scheduled_retry(&fixture, "retry").await;
    let resolved = dead_letter(&fixture, "resolved").await;
    dead_letter(&fixture, "open").await;
    fixture
        .backdate("resolved", "terminal_at", Duration::from_hours(1))
        .await;
    let resolution = vec![
        Value::Integer(unix_ms(SystemTime::now())),
        Value::Integer(resolved),
    ];
    fixture
        .state
        .exec(RESOLVE_SQL, resolution)
        .await
        .expect("resolve dead row");
    let shared = fixture.shared(settings());
    let mut schedule = BacklogSchedule::default();
    let start = Instant::now();
    shared.refresh_backlog(&mut schedule, start).await;
    let diagnostics = shared.diagnostics();
    assert_eq!(
        (diagnostics.dead_rows, diagnostics.unresolved_dead_rows),
        (2, 1)
    );
    assert!(
        diagnostics.oldest_dead_age >= Duration::from_mins(59),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.oldest_retry_age >= Duration::from_mins(119),
        "{diagnostics:?}"
    );
    dead_letter(&fixture, "later").await;
    shared
        .refresh_backlog(&mut schedule, start + Duration::from_secs(5))
        .await;
    assert_eq!(shared.diagnostics().dead_rows, 2);
    shared
        .refresh_backlog(&mut schedule, start + Duration::from_mins(1))
        .await;
    assert_eq!(shared.diagnostics().dead_rows, 3);
    fixture.close().await;
}

#[tokio::test]
async fn bulk_stale_sweep_counts_every_row() {
    let fixture = Fixture::open().await;
    for id in ["a", "b", "c", "d"] {
        fixture.admit(id, id).await;
        fixture
            .backdate(id, "created_at", Duration::from_hours(1))
            .await;
    }
    let shared = fixture.shared(settings());
    shared
        .clean(
            Cleaner::StaleSweep,
            SystemTime::now(),
            Duration::from_secs(1),
        )
        .await;
    assert_eq!(shared.diagnostics().transition(TransitionLabel::Stale), 4);
    assert_eq!(shared.totals.snapshot().discarded.stale, 4);
    assert_eq!(fixture.row("a").await, Row::stale(0));
    fixture.close().await;
}

#[tokio::test]
async fn dead_backlog_is_exposed_without_inflating_local_depth() {
    let fixture = Fixture::open().await;
    for id in ["one", "two"] {
        dead_letter(&fixture, id).await;
    }
    let (handler, _jobs) = recorder();
    let running = fixture.start(handler, settings());
    let inbox = running.inbox.clone();
    wait_until("terminal backlog", || {
        let diagnostics = inbox.diagnostics();
        (diagnostics.dead_rows, diagnostics.unresolved_dead_rows) == (2, 2)
    })
    .await;
    wait_until("sampled queue", || {
        inbox.queue_snapshot().depth() == Some(0)
    })
    .await;
    assert_eq!(inbox.diagnostics().local_buffered_depth, 0);
    running.close().await;
    fixture.close().await;
}

#[tokio::test]
async fn unresolved_effect_overrides_handler_success_in_totals_and_analytics() {
    let fixture = Fixture::open().await;
    fixture.admit("unresolved", "unresolved").await;
    fixture
        .state
        .exec(
            "UPDATE chatbot_webhook_inbox_metadata SET command_effect='generation'",
            vec![],
        )
        .await
        .expect("generation began");
    let running = fixture.start(Handler(|_: Job| std::future::ready(())), settings());
    fixture
        .settled("unresolved", &Row::dead("outcome_unknown"))
        .await;
    running.close().await;
    let attempts = running.inbox.totals().attempts;
    assert_eq!((attempts.success, attempts.outcome_unknown), (0, 1));
    assert_eq!(
        fixture.observed.outcomes(),
        [Some(chatbot_platform::analytics::Outcome::Unknown)]
    );
    fixture.close().await;
}
