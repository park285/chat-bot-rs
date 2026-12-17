use std::sync::Arc;
use std::time::Duration;

use chatbot_platform::digest::log_ref;
use chatbot_provider::ai::TokenUsage;
use sqlitedb::rusqlite::Connection;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use workercontract::WorkerTotals;

use super::super::memoryv2::memtypes::Snapshot;
use super::super::{CompactError, Exchange, PreGeneration, StoreError};
use super::fakes::{MODEL, Script, Setup, StoreFixture, TestGuard, padded};
use super::hold_writer;
use super::{ROOM, USER};
use crate::testsupport::logs::Logs;

const WAIT_FOR_GUARD: Duration = Duration::from_secs(3);

const BLOCK_ALL: Script = Script {
    blocked: usize::MAX,
    failing: 0,
    panicking: 0,
};

async fn seeded(setup: Setup, sids: &[&str]) -> StoreFixture {
    let fixture = StoreFixture::open(setup).await;
    for sid in sids {
        fixture.seed(sid, 13_000).await;
        fixture.seed(sid, 13_000).await;
    }
    fixture
}

async fn totals_until(
    fixture: &StoreFixture,
    done: impl Fn(&WorkerTotals) -> bool,
) -> WorkerTotals {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let totals = fixture.store.totals();
        if done(&totals) {
            return totals;
        }
        assert!(
            Instant::now() < deadline,
            "totals never reached the expected state: {totals:?}"
        );
        sleep(Duration::from_millis(5)).await;
    }
}

fn contiguous(snapshot: &Snapshot) -> bool {
    let first = snapshot.state_meta.last_compacted_turn_id + 1;
    snapshot
        .recent
        .iter()
        .zip(first..)
        .all(|(turn, want)| turn.turn_id == want)
}

#[tokio::test]
async fn append_returns_before_the_scheduled_compaction_finishes() {
    let fixture = seeded(Setup::default(), &["sid-async"]).await;
    fixture.generator.script(Script {
        blocked: 1,
        ..Script::default()
    });
    let appended = timeout(Duration::from_secs(1), fixture.append("sid-async", "질문")).await;
    assert_eq!(
        appended.expect("append returned while compaction blocks"),
        Ok(())
    );
    fixture.generator.started(1).await;
    assert_eq!(fixture.store.shared.claimed("sid-async"), (true, false));
    fixture.generator.release(1);
    fixture.idle("sid-async").await;
    fixture.close().await;
}

#[tokio::test]
async fn appends_during_a_run_trigger_a_rerun_that_drains_the_work() {
    let fixture = seeded(Setup::compacting(), &["sid-rerun"]).await;
    fixture.generator.script(Script {
        blocked: 1,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-rerun", "질문1").await, Ok(()));
    fixture.generator.started(1).await;
    for prompt in ["질문2", "질문3"] {
        let pair = [padded(prompt), padded("답변")];
        let appended = fixture.append_pair("sid-rerun", [&pair[0], &pair[1]]).await;
        assert_eq!(appended, Ok(()));
    }
    assert_eq!(fixture.store.shared.claimed("sid-rerun"), (true, true));
    fixture.generator.release(1);
    fixture.idle("sid-rerun").await;
    assert!(fixture.generator.calls() >= 2);
    let shared = &fixture.store.shared;
    assert_eq!(
        shared
            .maybe_compact("sid-rerun", StoreFixture::deadline())
            .await,
        Ok(false)
    );
    fixture.close().await;
}

#[tokio::test]
async fn pending_wakeup_survives_a_failed_run() {
    let mut setup = Setup::compacting();
    setup.policy.max_sequential_compactions = 1;
    let fixture = seeded(setup, &["sid-idle"]).await;
    fixture.generator.script(Script {
        blocked: 1,
        failing: 1,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-idle", "질문1").await, Ok(()));
    fixture.generator.started(1).await;
    assert_eq!(fixture.append("sid-idle", &padded("질문2")).await, Ok(()));
    fixture.generator.release(1);
    fixture.generator.started(2).await;
    fixture.idle("sid-idle").await;
    let totals = fixture.store.totals();
    assert_eq!((totals.attempts.success, totals.attempts.failed), (1, 0));
    fixture.close().await;
}

#[tokio::test]
async fn the_pool_bounds_concurrent_sessions_and_reports_its_queue() {
    let sids = ["sid-b1", "sid-b2", "sid-b3", "sid-b4", "sid-b5"];
    let mut setup = Setup::default();
    setup.compaction.workers = 2;
    let fixture = seeded(setup, &sids).await;
    fixture.generator.script(BLOCK_ALL);
    for sid in sids {
        assert_eq!(fixture.append(sid, "질문").await, Ok(()));
    }
    fixture.generator.started(1).await;
    fixture.generator.started(2).await;
    let queue = format!("{:?}", fixture.store.queue_snapshot());
    assert!(queue.contains("depth: 3"), "{queue}");
    assert_eq!(fixture.store.executor_snapshot().in_flight, 2);
    fixture.generator.release(64);
    for sid in sids {
        fixture.idle(sid).await;
    }
    assert_eq!(fixture.generator.peak(), 2);
    let totals = totals_until(&fixture, |totals| totals.attempts.success == 5).await;
    assert_eq!(totals.admissions.accepted, 5);
    fixture.close().await;
}

fn owned_exchange(index: usize) -> (String, String) {
    (
        format!("concurrent:{index}"),
        padded(&format!("동시 질문 {index}")),
    )
}

#[tokio::test]
async fn concurrent_appends_during_compaction_lose_nothing() {
    let fixture = seeded(Setup::compacting(), &["sid-race"]).await;
    fixture.generator.script(Script {
        blocked: 1,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-race", &padded("first")).await, Ok(()));
    fixture.generator.started(1).await;
    let tasks: Vec<_> = (0..8)
        .map(|index| {
            let store = fixture.store.clone();
            tokio::spawn(async move {
                let (key, prompt) = owned_exchange(index);
                let exchange = Exchange {
                    session_id: "sid-race",
                    room_id: ROOM,
                    user_id: USER,
                    prompt: &prompt,
                    answer: "답변",
                    usage: TokenUsage {
                        input: 13_000,
                        output: 300,
                        ..TokenUsage::default()
                    },
                    model: MODEL,
                    idempotency_key: &key,
                    persona: None,
                };
                store.append_turn_pair_idempotent(&exchange, None).await
            })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.expect("append task"), Ok(()));
    }
    fixture.generator.release(64);
    fixture.idle("sid-race").await;
    let snapshot = fixture.snapshot("sid-race").await;
    let last = snapshot.recent.last().map(|turn| turn.turn_id);
    assert_eq!(
        (
            last,
            snapshot.recent_meta.turn_seq,
            snapshot.recent_meta.exchange_seq
        ),
        (Some(22), 22, 11)
    );
    assert!(contiguous(&snapshot) && snapshot.state_meta.summary_version >= 2);
    assert!(fixture.generator.calls() >= 2);
    fixture.close().await;
}

#[tokio::test]
async fn close_during_generation_commits_nothing_and_releases_the_claim() {
    let fixture = seeded(Setup::compacting(), &["sid-close"]).await;
    fixture.generator.script(BLOCK_ALL);
    assert_eq!(fixture.append("sid-close", "질문").await, Ok(()));
    fixture.generator.started(1).await;
    let before = fixture.snapshot("sid-close").await;
    let closed = fixture
        .store
        .close(Instant::now() + Duration::from_secs(5))
        .await;
    assert_eq!(closed, Ok(()));
    let after = fixture.snapshot("sid-close").await;
    assert!(before.recent == after.recent && before.state_meta == after.state_meta);
    assert_eq!(fixture.store.shared.claimed("sid-close"), (false, false));
    let totals = fixture.store.totals();
    assert_eq!(
        (
            totals.attempts.canceled,
            fixture.store.executor_snapshot().running_workers
        ),
        (1, 0)
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_commit_that_misses_its_deadline_behind_the_writer_leaves_a_loadable_session() {
    let fixture = seeded(Setup::compacting(), &["sid-writer"]).await;
    let before = fixture.snapshot("sid-writer").await;
    let held = hold_writer(&fixture.state.db).await;
    let shared = Arc::clone(&fixture.store.shared);
    let deadline = Instant::now() + Duration::from_millis(300);
    assert_eq!(
        shared.maybe_compact("sid-writer", deadline).await,
        Err(CompactError::Timeout)
    );
    held.release().await;
    let after = fixture.snapshot("sid-writer").await;
    assert!(before.recent == after.recent && before.state == after.state);
    assert_eq!(
        shared
            .maybe_compact("sid-writer", StoreFixture::deadline())
            .await,
        Ok(true)
    );
    assert!(contiguous(&fixture.snapshot("sid-writer").await));
    fixture.close().await;
}

#[tokio::test]
async fn dropping_pre_generation_mid_generate_releases_the_claim() {
    let fixture = StoreFixture::open(Setup::compacting()).await;
    fixture.seed("sid-drop", 1000).await;
    fixture.seed("sid-drop", 1000).await;
    fixture.generator.script(BLOCK_ALL);
    let store = fixture.store.clone();
    let task = tokio::spawn(async move {
        let request = PreGeneration {
            revision: None,
            session_id: "sid-drop",
            model: MODEL,
            input_tokens: 13_000,
            require_budget: false,
        };
        store.compact_before_generation(request).await
    });
    fixture.generator.started(1).await;
    assert_eq!(fixture.store.shared.claimed("sid-drop"), (true, false));
    task.abort();
    assert!(task.await.is_err_and(|error| error.is_cancelled()));
    assert_eq!(fixture.store.shared.claimed("sid-drop"), (false, false));
    fixture.generator.release(64);
    fixture.close().await;
}

#[tokio::test]
async fn a_rescheduled_session_stays_claimed_after_a_timed_out_job() {
    let mut setup = Setup::compacting();
    setup.compaction.job_timeout = Duration::from_millis(300);
    let fixture = seeded(setup, &["sid-retry"]).await;
    fixture.generator.script(Script {
        blocked: 2,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-retry", "질문1").await, Ok(()));
    fixture.generator.started(1).await;
    totals_until(&fixture, |totals| totals.attempts.timeout == 1).await;
    assert_eq!(fixture.store.shared.claimed("sid-retry"), (false, false));
    assert_eq!(fixture.append("sid-retry", "질문2").await, Ok(()));
    fixture.generator.started(2).await;
    sleep(Duration::from_millis(20)).await;
    assert_eq!(fixture.store.shared.claimed("sid-retry"), (true, false));
    fixture.generator.release(2);
    fixture.idle("sid-retry").await;
    fixture.close().await;
}

#[tokio::test]
async fn a_full_queue_rejects_the_session_and_releases_its_claim() {
    let (logs, _guard) = Logs::capture();
    let mut setup = Setup::default();
    setup.compaction.queue_size = 1;
    let fixture = seeded(setup, &["sid-a", "sid-b", "sid-c"]).await;
    fixture.generator.script(BLOCK_ALL);
    assert_eq!(fixture.append("sid-a", "질문").await, Ok(()));
    fixture.generator.started(1).await;
    assert_eq!(fixture.append("sid-b", "질문").await, Ok(()));
    assert_eq!(fixture.append("sid-c", "질문").await, Ok(()));
    let claims = ["sid-b", "sid-c"].map(|sid| fixture.store.shared.claimed(sid));
    assert_eq!(claims, [(true, true), (false, false)]);
    let admissions = fixture.store.totals().admissions;
    assert_eq!((admissions.accepted, admissions.rejected), (2, 1));
    let full = logs.lines("session_memoryv2_compaction_queue_full");
    assert_eq!(full[0].fields.get("sid_ref"), Some(&log_ref("sid-c")));
    fixture.generator.release(64);
    fixture.idle("sid-a").await;
    fixture.idle("sid-b").await;
    fixture.close().await;
}

#[tokio::test]
async fn stale_queued_sessions_are_discarded_and_released() {
    let mut setup = Setup::default();
    setup.compaction.max_queue_age = Duration::from_millis(100);
    let fixture = seeded(setup, &["sid-run", "sid-stale"]).await;
    fixture.generator.script(BLOCK_ALL);
    assert_eq!(fixture.append("sid-run", "질문").await, Ok(()));
    fixture.generator.started(1).await;
    assert_eq!(fixture.append("sid-stale", "질문").await, Ok(()));
    totals_until(&fixture, |totals| totals.discarded.stale == 1).await;
    assert_eq!(fixture.store.shared.claimed("sid-stale"), (false, false));
    fixture.generator.release(64);
    fixture.idle("sid-run").await;
    fixture.close().await;
}

#[tokio::test]
async fn close_drains_queued_work_and_refuses_new_compactions() {
    let fixture = seeded(Setup::default(), &["sid-x", "sid-y"]).await;
    fixture.generator.script(BLOCK_ALL);
    assert_eq!(fixture.append("sid-x", "질문").await, Ok(()));
    fixture.generator.started(1).await;
    assert_eq!(fixture.append("sid-y", "질문").await, Ok(()));
    assert_eq!(
        fixture
            .store
            .close(Instant::now() + Duration::from_secs(5))
            .await,
        Ok(())
    );
    let totals = fixture.store.totals();
    assert_eq!(
        (totals.discarded.shutdown, totals.attempts.canceled),
        (1, 1)
    );
    assert_eq!(fixture.append("sid-y", "after close").await, Ok(()));
    assert_eq!(fixture.store.shared.claimed("sid-y"), (false, false));
    let request = PreGeneration {
        revision: None,
        session_id: "sid-y",
        model: MODEL,
        input_tokens: 13_000,
        require_budget: false,
    };
    let refused = fixture.store.compact_before_generation(request).await;
    assert_eq!(refused, Err(StoreError::Closed));
    fixture.close().await;
}

#[tokio::test]
async fn a_panicking_generation_is_isolated_and_the_session_recovers() {
    let (logs, _guard) = Logs::capture();
    let fixture = seeded(Setup::compacting(), &["sid-panic"]).await;
    fixture.generator.script(Script {
        panicking: 1,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-panic", "질문1").await, Ok(()));
    let totals = totals_until(&fixture, |totals| totals.attempts.panic == 1).await;
    assert_eq!(totals.attempts.success, 0);
    fixture.idle("sid-panic").await;
    let panics = logs.lines("managed_worker_job_panicked");
    assert_eq!(panics.len(), 1);
    let kind = panics[0].fields.get("kind").map(String::as_str);
    assert_eq!(kind, Some("memoryv2_compaction"));
    assert_eq!(fixture.append("sid-panic", "질문2").await, Ok(()));
    totals_until(&fixture, |totals| totals.attempts.success == 1).await;
    assert!(
        fixture
            .snapshot("sid-panic")
            .await
            .state_meta
            .summary_version
            >= 1
    );
    fixture.close().await;
}

fn pre_generate(fixture: &StoreFixture, sid: &'static str) -> JoinHandle<Result<bool, StoreError>> {
    let store = fixture.store.clone();
    tokio::spawn(async move {
        let request = PreGeneration {
            revision: None,
            session_id: sid,
            model: MODEL,
            input_tokens: 13_000,
            require_budget: false,
        };
        store.compact_before_generation(request).await
    })
}

async fn lock_database(fixture: &StoreFixture) -> Connection {
    let path = fixture
        .state
        .db
        .read(|connection| {
            Ok::<_, sqlitedb::Error>(connection.path().unwrap_or_default().to_owned())
        })
        .await
        .expect("read database path");
    let connection = Connection::open(path).expect("open a second connection");
    connection
        .execute_batch("BEGIN IMMEDIATE")
        .expect("take the database write lock");
    connection
}

async fn until_committing(fixture: &StoreFixture, sid: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fixture.store.shared.committing(sid) {
        assert!(Instant::now() < deadline, "the commit never started");
        sleep(Duration::from_millis(5)).await;
    }
}

async fn commit_blocked_after_a_dropped_caller(sid: &'static str) -> (StoreFixture, Connection) {
    let fixture = seeded(Setup::compacting(), &[sid]).await;
    let blocker = lock_database(&fixture).await;
    let first = pre_generate(&fixture, sid);
    fixture.generator.started(1).await;
    until_committing(&fixture, sid).await;
    first.abort();
    assert!(first.await.is_err_and(|error| error.is_cancelled()));
    (fixture, blocker)
}

#[tokio::test]
async fn a_compaction_waiting_for_the_cpu_permit_gives_up_at_its_deadline() {
    let mut setup = Setup::compacting();
    setup.guard = TestGuard::held();
    setup.compaction.job_timeout = Duration::from_millis(300);
    let fixture = seeded(setup, &["sid-cpu-a", "sid-cpu-b"]).await;
    let first = pre_generate(&fixture, "sid-cpu-a");
    let deadline = Instant::now() + WAIT_FOR_GUARD;
    while fixture.guard.checks().is_empty() {
        assert!(
            Instant::now() < deadline,
            "the first compaction never reached the guard"
        );
        sleep(Duration::from_millis(5)).await;
    }
    let started = Instant::now();
    let second = timeout(WAIT_FOR_GUARD, pre_generate(&fixture, "sid-cpu-b")).await;
    let waited = started.elapsed();
    fixture.guard.release();
    assert_eq!(
        second.map(|joined| joined.expect("join")),
        Ok(Err(StoreError::Compact(CompactError::Timeout)))
    );
    assert!(waited < Duration::from_secs(2), "waited {waited:?}");
    assert!(first.await.expect("join").is_err());
    fixture.close().await;
}

#[tokio::test]
async fn dropping_pre_generation_mid_commit_holds_the_claim_until_the_commit_lands() {
    let (fixture, blocker) = commit_blocked_after_a_dropped_caller("sid-commit").await;
    assert_eq!(fixture.store.shared.claimed("sid-commit"), (true, false));
    let second = pre_generate(&fixture, "sid-commit");
    sleep(Duration::from_millis(100)).await;
    assert_eq!(fixture.generator.calls(), 1);
    drop(blocker);
    assert_eq!(second.await.expect("second caller finished"), Ok(false));
    assert_eq!(fixture.store.shared.claimed("sid-commit"), (false, false));
    let after = fixture.snapshot("sid-commit").await;
    assert!(after.state_meta.summary_version == 1 && contiguous(&after));
    fixture.close().await;
}

#[tokio::test]
async fn close_waits_for_a_commit_left_by_a_dropped_caller() {
    let (fixture, blocker) = commit_blocked_after_a_dropped_caller("sid-orphan").await;
    let early = fixture
        .store
        .close(Instant::now() + Duration::from_millis(200))
        .await;
    assert!(early.is_err());
    drop(blocker);
    let closed = fixture
        .store
        .close(Instant::now() + Duration::from_secs(5))
        .await;
    assert_eq!(closed, Ok(()));
    assert_eq!(fixture.store.shared.claimed("sid-orphan"), (false, false));
    assert_eq!(
        fixture
            .snapshot("sid-orphan")
            .await
            .state_meta
            .summary_version,
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_waiting_request_recomposes_instead_of_reusing_a_stale_count() {
    let sid = "sid-revision";
    let f = seeded(Setup::compacting(), &[sid]).await;
    f.generator.script(Script {
        blocked: 1,
        ..Script::default()
    });
    let first = pre_generate(&f, sid);
    f.generator.started(1).await;
    let old = f.snapshot(sid).await;
    let limit = f.store.input_admission_limit(MODEL);
    assert!(limit > 0);
    let req = PreGeneration {
        revision: Some(crate::session::SessionRevision::from_snapshot(&old)),
        session_id: sid,
        model: MODEL,
        input_tokens: limit,
        require_budget: false,
    };
    let mut waiting = Box::pin(f.store.compact_before_generation(req));
    assert!(
        timeout(Duration::from_millis(60), &mut waiting)
            .await
            .is_err()
    );
    f.generator.release(1);
    assert_eq!(first.await.unwrap(), Ok(true));
    let result = waiting.await;
    let new = f.snapshot(sid).await;
    let control = f
        .store
        .compact_before_generation(PreGeneration {
            revision: Some(crate::session::SessionRevision::from_snapshot(&new)),
            input_tokens: limit - 1500,
            ..req
        })
        .await;
    assert_ne!(
        old.state_meta.summary_version,
        new.state_meta.summary_version
    );
    assert_eq!(result, Ok(true));
    assert_eq!(control, Ok(false));
    f.close().await;
}
