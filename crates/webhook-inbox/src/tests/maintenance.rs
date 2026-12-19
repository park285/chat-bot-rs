use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use super::{Fixture, Logs, POLICY, settings};
use crate::maintain::Cleaner;
use crate::{Settings, TransitionLabel};
use chatbot_state::storage::statedb::unix_ms;
use chatbot_state::storage::webhook_inbox::{InboxPolicy, Settlement};

const EXPIRE_SQL: &str =
    "UPDATE iris_webhook_inbox SET lease_until = ?1 WHERE status = 'processing'";
const COMPLETED_SQL: &str = "SELECT count(*) FROM iris_webhook_inbox WHERE status = 'completed'";

fn batches() -> Settings {
    Settings {
        prune_batch_size: 2,
        prune_max_batches: 3,
        ..settings()
    }
}

async fn expired_claims(fixture: &Fixture, prefix: &str, count: usize) {
    for index in 0..count {
        let id = format!("{prefix}-{index}");
        fixture.admit(&id, &id).await;
    }
    let claimed = fixture.repo.claim(count).await.expect("claim rows");
    assert_eq!(claimed.items.len(), count);
    let past = unix_ms(SystemTime::now() - Duration::from_mins(1));
    fixture
        .state
        .exec(EXPIRE_SQL, vec![Value::Integer(past)])
        .await
        .expect("expire leases");
}

async fn completed_rows(fixture: &Fixture) -> i64 {
    fixture
        .state
        .db
        .read(|connection| {
            connection
                .query_row(COMPLETED_SQL, [], |row| row.get(0))
                .map_err(|source| {
                    chatbot_state::storage::webhook_inbox::Error::Sql("count completed", source)
                })
        })
        .await
        .expect("count completed rows")
}

async fn retired(fixture: &Fixture, id: &str) {
    fixture.admit(id, id).await;
    let item = fixture.claim_one().await;
    fixture
        .repo
        .settle(&item, Settlement::Succeeded, None)
        .await
        .expect("complete row");
    fixture
        .backdate(id, "terminal_at", Duration::from_hours(193))
        .await;
}

#[tokio::test]
async fn maintenance_pass_is_bounded_and_accounts_every_batch() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    expired_claims(&fixture, "lease", 8).await;
    for index in 0..8 {
        let id = format!("stale-{index}");
        fixture.admit(&id, &id).await;
        fixture
            .backdate(&id, "created_at", Duration::from_hours(1))
            .await;
    }
    let shared = fixture.shared(batches());
    let budget = Duration::from_secs(5);
    shared
        .clean(Cleaner::LeaseRecovery, SystemTime::now(), budget)
        .await;
    shared
        .clean(Cleaner::StaleSweep, SystemTime::now(), budget)
        .await;
    let diagnostics = shared.diagnostics();
    assert_eq!(diagnostics.transition(TransitionLabel::Retry), 6);
    assert_eq!(diagnostics.transition(TransitionLabel::Stale), 6);
    assert_eq!(shared.totals.snapshot().discarded.stale, 6);
    let recovered = logs.lines("webhook_inbox_lease_recovery_pass_capped");
    let swept = logs.lines("webhook_inbox_stale_sweep_pass_capped");
    assert_eq!((recovered.len(), recovered[0].field("recovered")), (1, "6"));
    assert_eq!((swept.len(), swept[0].field("swept")), (1, "6"));
    fixture.close().await;
}

#[tokio::test]
async fn maintenance_cleaners_have_independent_deadlines() {
    let (logs, _guard) = Logs::capture();
    let policy = InboxPolicy {
        lease: Duration::from_millis(90),
        ..POLICY
    };
    let fixture = Fixture::with_policy(policy).await;
    let shared = fixture.shared(batches());
    let held = fixture.hold_writer().await;
    let started = Instant::now();
    shared.maintain(&mut None).await;
    let elapsed = started.elapsed();
    held.release().await;
    assert!(
        elapsed < Duration::from_millis(500),
        "maintenance took {elapsed:?}"
    );
    let exceeded: Vec<String> = logs
        .lines("webhook_inbox_maintenance_cleaner_deadline_exceeded")
        .iter()
        .map(|line| line.field("cleaner").to_owned())
        .collect();
    assert_eq!(
        exceeded,
        ["lease_recovery", "stale_sweep", "terminal_prune"]
    );
    for failed in ["lease_recovery", "stale_sweep", "terminal_prune"] {
        assert_eq!(logs.count(&format!("webhook_inbox_{failed}_failed")), 0);
    }
    fixture.close().await;
}

#[tokio::test]
async fn maintenance_parent_cancellation_is_not_a_cleaner_deadline() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    expired_claims(&fixture, "lease", 2).await;
    let shared = fixture.shared(batches());
    shared.loops.cancel();
    shared.maintain(&mut None).await;
    assert_eq!(
        logs.count("webhook_inbox_maintenance_cleaner_deadline_exceeded"),
        0
    );
    assert_eq!(
        fixture
            .draws
            .calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(fixture.statuses("processing").await, 2);
    fixture.close().await;
}

#[tokio::test]
async fn maintenance_keeps_committed_batch_accounting_on_the_next_error() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    expired_claims(&fixture, "lease", 4).await;
    fixture.draws.fail_from(1);
    let shared = fixture.shared(batches());
    shared
        .clean(
            Cleaner::LeaseRecovery,
            SystemTime::now(),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(shared.diagnostics().transition(TransitionLabel::Retry), 2);
    let failed = logs.lines("webhook_inbox_lease_recovery_failed");
    assert_eq!((failed.len(), failed[0].field("recovered")), (1, "2"));
    assert!(
        failed[0].field("error").contains("draw ledger unavailable"),
        "{failed:?}"
    );
    fixture.close().await;
}

#[tokio::test]
async fn terminal_prune_runs_first_and_then_waits_for_its_interval() {
    let (logs, _guard) = Logs::capture();
    let fixture = Fixture::open().await;
    retired(&fixture, "old-1").await;
    retired(&fixture, "old-2").await;
    let shared = fixture.shared(settings());
    let mut last_prune = None;
    shared.maintain(&mut last_prune).await;
    assert_eq!(completed_rows(&fixture).await, 0);
    retired(&fixture, "old-3").await;
    shared.maintain(&mut last_prune).await;
    assert_eq!(completed_rows(&fixture).await, 1);
    last_prune = Some(Instant::now() - Duration::from_mins(2));
    shared.maintain(&mut last_prune).await;
    assert_eq!(completed_rows(&fixture).await, 0);
    let pruned: Vec<String> = logs
        .lines("webhook_inbox_terminal_rows_pruned")
        .iter()
        .map(|line| line.field("rows").to_owned())
        .collect();
    assert_eq!(pruned, ["2", "1"]);
    fixture.close().await;
}

#[tokio::test]
async fn blocked_draw_pages_use_the_batch_budget_without_inflating_transition_counts() {
    for cleaner in [Cleaner::LeaseRecovery, Cleaner::StaleSweep] {
        let fixture = Fixture::open().await;
        let label = if cleaner == Cleaner::LeaseRecovery {
            expired_claims(&fixture, "work", 3).await;
            TransitionLabel::Retry
        } else {
            stale_page(&fixture).await;
            TransitionLabel::Stale
        };
        super::lock(&fixture.draws.evidence).blocked =
            vec!["message:work-0".to_owned(), "message:work-1".to_owned()];
        let shared = fixture.shared(Settings {
            prune_batch_size: 1,
            ..batches()
        });
        shared
            .clean(cleaner, SystemTime::now(), Duration::from_secs(5))
            .await;
        assert_eq!(shared.diagnostics().transition(label), 1);
        let (blocked, ordinary) = if cleaner == Cleaner::LeaseRecovery {
            ("processing", "pending")
        } else {
            ("pending", "completed")
        };
        assert_eq!(fixture.row("work-0").await.status, blocked);
        assert_eq!(fixture.row("work-1").await.status, blocked);
        assert_eq!(fixture.row("work-2").await.status, ordinary);
        fixture.close().await;
    }
}

async fn stale_page(fixture: &Fixture) {
    let past = SystemTime::now() - Duration::from_hours(1);
    for id in ["work-0", "work-1", "work-2"] {
        fixture.admit(id, id).await;
        fixture.stamp(id, "created_at", past).await;
    }
}
