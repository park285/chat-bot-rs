use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::OptionalExtension;
use sqlitedb::rusqlite::types::Value;
use workercontract::{AttemptTotals, WorkerTotals};

use super::{Fixture, Handler, Job, Logs, Row, settings, wait_until};
use crate::item::{self, Slot};
use crate::maintain::Cleaner;
use crate::shared::Shared;
use crate::{Dispatcher, Outcome, Settings, TransitionLabel};
use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use chatbot_state::storage::webhook_inbox::{DeadReason, Error, Item};

const STATUS_SQL: &str = "SELECT status FROM iris_webhook_inbox WHERE message_id = ?1";
const STEAL_SQL: &str =
    "UPDATE iris_webhook_inbox SET claim_token = 'ffffffff-ffff-ffff-ffff-ffffffffffff'";
const RESET_SQL: &str = "UPDATE iris_webhook_inbox SET status = 'pending', claim_token = NULL, lease_until = NULL, created_at = ?2 WHERE id = ?1";
const AVAILABLE_SQL: &str = "SELECT available_at FROM iris_webhook_inbox WHERE message_id = ?1";
const ATTEMPTS_SQL: &str = "UPDATE iris_webhook_inbox SET attempts = ?1 WHERE id = ?2";

fn queued_status(tx: &Tx<'_>) -> Result<Option<String>, Error> {
    tx.query_row(STATUS_SQL, ["message:priority"], |row| row.get(0))
        .optional()
        .map_err(|source| Error::Sql("read queued status", source))
}

#[tokio::test]
async fn finalize_settles_before_a_queued_write() {
    let fixture = Fixture::open().await;
    fixture.admit("priority", "priority").await;
    let item = fixture.claim_one().await;
    let shared = fixture.shared(settings());
    let held = fixture.hold_writer().await;
    let db = Arc::clone(&fixture.state.db);
    let queued = tokio::spawn(async move {
        db.write(WriteOptions::default(), queued_status)
            .await
            .expect("queued write")
    });
    tokio::task::yield_now().await;
    let finalizing = Arc::clone(&shared);
    let settled = tokio::spawn(async move {
        finalizing.finalize(&item, Outcome::Success, true).await;
    });
    tokio::task::yield_now().await;
    held.release().await;
    settled.await.expect("finalize");
    assert_eq!(
        queued.await.expect("queued write").as_deref(),
        Some("completed")
    );
    assert_eq!(shared.totals.snapshot().attempts.success, 1);
    fixture.close().await;
}

#[tokio::test]
async fn unattempted_outcomes_are_released_without_consuming_an_attempt() {
    for outcome in [Outcome::Rejected, Outcome::Shutdown] {
        let fixture = Fixture::open().await;
        let shared = fixture.shared(settings());
        let id = outcome.as_str();
        fixture.admit(id, id).await;
        let item = fixture.claim_one().await;
        assert_eq!(item.message_id, format!("message:{id}"));
        assert_eq!(item.attempts, 1);
        shared.finalize(&item, outcome, false).await;
        assert_eq!(fixture.row(id).await, Row::pending(0, ""));
        let diagnostics = shared.diagnostics();
        assert_eq!(diagnostics.transition(TransitionLabel::Released), 1);
        assert_eq!(diagnostics.transition(TransitionLabel::Retry), 0);
        assert_eq!(
            shared.totals.snapshot().discarded.shutdown,
            u64::from(outcome == Outcome::Shutdown)
        );
        fixture.close().await;
    }
}

#[tokio::test]
async fn unknown_outcome_counts_one_unknown_attempt_even_when_settlement_fails() {
    for lost in [false, true] {
        let fixture = Fixture::open().await;
        fixture.admit("draw", "draw").await;
        let mut item = fixture.claim_one().await;
        if lost {
            item.claim_token = "0".repeat(32);
        }
        let shared = fixture.shared(settings());
        shared.finalize(&item, Outcome::Unknown, true).await;
        let attempts = shared.totals.snapshot().attempts;
        assert_eq!(
            attempts,
            AttemptTotals {
                outcome_unknown: 1,
                ..AttemptTotals::default()
            }
        );
        let status = if lost { "processing" } else { "manual_review" };
        assert_eq!(
            fixture.row("draw").await.status,
            status,
            "lost claim {lost}"
        );
        let label = if lost {
            TransitionLabel::ClaimLost
        } else {
            TransitionLabel::Dead
        };
        assert_eq!(shared.diagnostics().transition(label), 1);
        fixture.close().await;
    }
}

async fn settle_stale(shared: &Arc<Shared>, mut item: Item, path: &str) {
    if path == "pool" {
        shared.finalize(&item, Outcome::Stale, false).await;
        return;
    }
    item.created_at -= Duration::from_hours(1);
    let (handler, mut jobs) = super::recorder();
    let generation = shared.dispatch_ready.ready_generation().unwrap();
    let slot = Slot::claim(shared, &item, generation);
    item::run(Arc::clone(shared), Arc::new(handler), item, slot).await;
    assert!(
        jobs.try_recv().is_err(),
        "a stale claim reached the handler"
    );
}

#[tokio::test]
async fn stale_finalization_preserves_durable_draw_evidence() {
    let cases = [
        ("started", "provider_started", TransitionLabel::Dead),
        ("handed", "handoff_completed", TransitionLabel::Succeeded),
    ];
    for path in ["pool", "claim"] {
        for (id, state, label) in cases {
            let fixture = Fixture::open().await;
            fixture.admit(id, id).await;
            let item = fixture.claim_one().await;
            fixture.draws.record(id, state);
            let shared = fixture.shared(settings());
            settle_stale(&shared, item, path).await;
            assert_eq!(
                shared.totals.snapshot(),
                WorkerTotals::default(),
                "{path} {id}"
            );
            let diagnostics = shared.diagnostics();
            let unknown = u64::from(label == TransitionLabel::Dead);
            let counted = (
                diagnostics.transition(label),
                diagnostics.transition(TransitionLabel::Stale),
                diagnostics.dead_reason(DeadReason::OutcomeUnknown),
            );
            assert_eq!(counted, (1, 0, unknown), "{path} {id}");
            fixture.close().await;
        }
    }
}

pub(super) async fn available_at(fixture: &Fixture, id: &str) -> i64 {
    let message_id = format!("message:{id}");
    fixture
        .state
        .db
        .read(move |connection| {
            connection
                .query_row(AVAILABLE_SQL, [message_id], |row| row.get(0))
                .map_err(|source| Error::Sql("read available_at", source))
        })
        .await
        .expect("read available_at")
}

#[tokio::test]
async fn retries_and_releases_are_scheduled_from_the_claimed_attempt() {
    let cases = [
        (1, Outcome::Failed, true, 1),
        (2, Outcome::Failed, true, 2),
        (2, Outcome::Shutdown, false, 2),
    ];
    for (attempts, outcome, handler_ran, hours) in cases {
        let fixture = Fixture::open().await;
        fixture.admit("scheduled", "scheduled").await;
        let mut item = fixture.claim_one().await;
        item.attempts = attempts;
        let args = vec![Value::Integer(attempts), Value::Integer(item.id)];
        fixture
            .state
            .exec(ATTEMPTS_SQL, args)
            .await
            .expect("set attempts");
        let shared = fixture.shared(settings());
        let delay = Duration::from_hours(hours);
        let earliest = unix_ms(SystemTime::now() + delay);
        shared.finalize(&item, outcome, handler_ran).await;
        let latest = unix_ms(SystemTime::now() + delay);
        let at = available_at(&fixture, "scheduled").await;
        assert!(
            (earliest..=latest).contains(&at),
            "{outcome:?} attempts {attempts}: {at} outside {earliest}..={latest}"
        );
        fixture.close().await;
    }
}

#[tokio::test]
async fn closed_database_is_logged_while_running_and_quiet_while_stopping() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    for id in ["running", "stopping"] {
        fixture.admit(id, id).await;
    }
    let claimed = fixture.repo.claim(2).await.expect("claim rows");
    assert_eq!(claimed.items.len(), 2);
    let shared = fixture.shared(settings());
    fixture
        .state
        .db
        .close()
        .await
        .expect("close state database");
    shared
        .finalize(&claimed.items[0], Outcome::Success, true)
        .await;
    shared.jobs.cancel();
    shared
        .finalize(&claimed.items[1], Outcome::Success, true)
        .await;
    let failed = logs.lines("webhook_inbox_finalize_failed");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(
        (failed[0].level, failed[0].field("outcome")),
        (tracing::Level::ERROR, "success")
    );
    assert_eq!(shared.diagnostics().transition(TransitionLabel::Failed), 2);
}

async fn expired_item(fixture: &Fixture, path: &str) -> Item {
    let mut item = fixture.claim_one().await;
    item.created_at -= Duration::from_hours(1);
    if path == "sweep" {
        let created = unix_ms(item.created_at);
        let args = vec![Value::Integer(item.id), Value::Integer(created)];
        fixture
            .state
            .exec(RESET_SQL, args)
            .await
            .expect("reset claimed row");
    }
    item
}

async fn discard_once(
    shared: &Arc<Shared>,
    dispatcher: &Arc<impl Dispatcher>,
    item: &Item,
    path: &str,
) {
    match path {
        "claim" => {
            let generation = shared.dispatch_ready.ready_generation().unwrap();
            let slot = Slot::claim(shared, item, generation);
            item::run(
                Arc::clone(shared),
                Arc::clone(dispatcher),
                item.clone(),
                slot,
            )
            .await;
        }
        "pool" => {
            shared.finalize(item, Outcome::Stale, false).await;
        }
        _ => {
            let budget = Duration::from_secs(1);
            shared
                .clean(Cleaner::StaleSweep, SystemTime::now(), budget)
                .await;
        }
    }
}

async fn discard(fixture: &Fixture, path: &str, settled: u64) {
    let shared = fixture.shared(Settings {
        max_queue_age: Duration::from_secs(1),
        ..settings()
    });
    let item = expired_item(fixture, path).await;
    let (handler, mut jobs) = super::recorder();
    let dispatcher = Arc::new(handler);
    discard_once(&shared, &dispatcher, &item, path).await;
    discard_once(&shared, &dispatcher, &item, path).await;
    assert!(
        jobs.try_recv().is_err(),
        "{path}: a stale job reached the handler"
    );
    let totals = shared.totals.snapshot();
    assert_eq!(
        (totals.discarded.stale, totals.attempts),
        (1, AttemptTotals::default()),
        "{path}"
    );
    let diagnostics = shared.diagnostics();
    let counted = (
        diagnostics.transition(TransitionLabel::Stale),
        super::settlements(&diagnostics),
    );
    assert_eq!(counted, (1, settled), "{path}");
    assert_eq!(diagnostics.local_buffered_depth, 0, "{path}");
}

#[tokio::test]
async fn stale_discard_counts_committed_rows_once() {
    for (path, settled) in [("claim", 2), ("pool", 2), ("sweep", 1)] {
        let fixture = Fixture::open().await;
        fixture.admit("expired", "expired").await;
        discard(&fixture, path, settled).await;
        assert_eq!(fixture.row("expired").await, Row::stale(1), "{path}");
        fixture.close().await;
    }
}

async fn steal_claim(db: &StateDb) {
    db.write(WriteOptions::default(), |tx| {
        tx.execute(STEAL_SQL, [])
            .map_err(|source| Error::Sql("steal claim", source))
    })
    .await
    .expect("steal claim");
}

fn reporter(outcome: Outcome, lose_claim: bool, db: Arc<StateDb>) -> impl Dispatcher {
    Handler(move |job: Job| {
        let db = Arc::clone(&db);
        async move {
            job.processing.report(outcome);
            if lose_claim {
                steal_claim(&db).await;
            }
        }
    })
}

async fn reported(outcome: Outcome, lose_claim: bool) -> (Row, WorkerTotals, u64) {
    let fixture = Fixture::open().await;
    fixture.admit("reported", "reported").await;
    let running = fixture.start(
        reporter(outcome, lose_claim, Arc::clone(&fixture.state.db)),
        settings(),
    );
    let label = match (lose_claim, outcome) {
        (true, _) => TransitionLabel::ClaimLost,
        (false, Outcome::Permanent) => TransitionLabel::Dead,
        (false, _) => TransitionLabel::Retry,
    };
    let inbox = running.inbox.clone();
    wait_until("reported transition", || {
        inbox.diagnostics().transition(label) == 1
    })
    .await;
    running.close().await;
    let row = fixture.row("reported").await;
    let succeeded = running
        .inbox
        .diagnostics()
        .transition(TransitionLabel::Succeeded);
    fixture.close().await;
    (row, running.inbox.totals(), succeeded)
}

#[tokio::test]
async fn reported_failures_count_after_settlement() {
    let cases = [
        (
            Outcome::Failed,
            false,
            Row::pending(1, "failed"),
            AttemptTotals {
                failed: 1,
                ..AttemptTotals::default()
            },
        ),
        (
            Outcome::Permanent,
            false,
            Row::dead("permanent"),
            AttemptTotals {
                failed: 1,
                ..AttemptTotals::default()
            },
        ),
        (
            Outcome::Failed,
            true,
            Row::terminal("processing", None, 1, ""),
            AttemptTotals {
                outcome_unknown: 1,
                ..AttemptTotals::default()
            },
        ),
        (
            Outcome::Success,
            true,
            Row::terminal("processing", None, 1, ""),
            AttemptTotals {
                outcome_unknown: 1,
                ..AttemptTotals::default()
            },
        ),
    ];
    for (outcome, lose_claim, row, attempts) in cases {
        let (got, totals, succeeded) = reported(outcome, lose_claim).await;
        assert_eq!(got, row, "{outcome:?} lost={lose_claim}");
        assert_eq!(totals.attempts, attempts, "{outcome:?} lost={lose_claim}");
        assert_eq!(succeeded, 0, "{outcome:?} lost={lose_claim}");
    }
}
