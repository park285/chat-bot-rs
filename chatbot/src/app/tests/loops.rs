use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_admin::audit::AuditLog;
use chatbot_state::storage::statedb::{StateDb, Tx};
use chatbot_state::testsupport::logs::Logs;
use chatbot_state::testsupport::{TempState, text};
use sqlitedb::WriteOptions;
use tokio_util::sync::CancellationToken;

use super::super::loops::{
    Domain, Prune, PruneError, Pruning, expiry_domains, run_expiry, run_prune, run_warmer,
};
use super::support::count;

const INTERVAL: Duration = Duration::from_secs(1);
const NONCE_ROWS: &str = "SELECT count(*) FROM iris_nonce";
const OBSERVED_ROWS: &str = "SELECT count(*) FROM observed_image_context";

#[tokio::test(start_paused = true)]
async fn warm_loop_warms_immediately_then_on_each_tick() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let counted = Arc::clone(&calls);
    let task = tokio::spawn(run_warmer(
        INTERVAL,
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
            std::future::ready(())
        },
        cancel.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    cancel.cancel();
    task.await.expect("warm loop");
}

#[tokio::test]
async fn warm_loop_warms_once_then_stops_on_a_cancelled_context() {
    let calls = AtomicUsize::new(0);
    let cancel = CancellationToken::new();
    cancel.cancel();
    run_warmer(
        INTERVAL,
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(())
        },
        cancel,
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn analytics_prune_runs_at_start_and_on_each_interval() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let counted = Arc::clone(&calls);
    let pruning = Pruning {
        interval: INTERVAL,
        failed: "admin_analytics_prune_failed",
    };
    let task = tokio::spawn(run_prune(
        pruning,
        move || {
            let call = counted.fetch_add(1, Ordering::SeqCst);
            std::future::ready(if call == 0 {
                Err(std::io::Error::other("database is locked"))
            } else {
                Ok(())
            })
        },
        cancel.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    cancel.cancel();
    task.await.expect("prune loop");
}

fn recording(name: &'static str, journal: &Arc<Mutex<Vec<&'static str>>>, fails: bool) -> Domain {
    let journal = Arc::clone(journal);
    let prune: Prune = Arc::new(move |_tx: &Tx<'_>, limit: usize| {
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
        assert_eq!(limit, 512);
        if fails {
            Err(PruneError("prune failed".into()))
        } else {
            Ok(0)
        }
    });
    Domain::Write { name, prune }
}

#[tokio::test]
async fn state_expiry_prunes_every_domain_even_after_a_failure() {
    let (logs, _guard) = Logs::capture();
    let state = TempState::open().await;
    let journal = Arc::new(Mutex::new(Vec::new()));
    let domains = vec![
        recording("nonce", &journal, true),
        recording("abuse", &journal, false),
        recording("audit", &journal, false),
    ];
    let cancel = CancellationToken::new();
    let task = tokio::spawn(run_expiry(
        Arc::clone(&state.db),
        domains,
        Duration::from_hours(1),
        cancel.clone(),
    ));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline
        && journal.lock().unwrap_or_else(PoisonError::into_inner).len() < 3
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    task.await.expect("expiry loop");
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["nonce", "abuse", "audit"]
    );
    let warned = logs.lines("state_expiry_failed");
    assert_eq!(warned.len(), 1);
    assert_eq!(warned[0].field("domain"), "nonce");
    assert!(
        warned[0].field("error").contains("prune failed"),
        "{warned:?}"
    );
    state.close().await;
}

async fn hold_writer(
    db: Arc<StateDb>,
) -> (tokio::task::JoinHandle<bool>, std::sync::mpsc::Sender<()>) {
    let (started, started_signal) = std::sync::mpsc::channel::<()>();
    let (release, release_signal) = std::sync::mpsc::channel::<()>();
    let holder = tokio::spawn(async move {
        db.write(WriteOptions::default(), move |_tx| {
            let _ = started.send(());
            let _ = release_signal.recv();
            Ok::<(), sqlitedb::rusqlite::Error>(())
        })
        .await
        .is_ok()
    });
    while started_signal.try_recv().is_err() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    (holder, release)
}

#[tokio::test]
async fn state_expiry_gives_up_on_a_domain_stuck_behind_the_writer() {
    let state = TempState::open().await;
    let (holder, release) = hold_writer(Arc::clone(&state.db)).await;
    let journal = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let task = tokio::spawn(run_expiry(
        Arc::clone(&state.db),
        vec![
            recording("nonce", &journal, false),
            recording("abuse", &journal, false),
        ],
        Duration::from_millis(200),
        cancel.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(!task.is_finished());
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        Vec::<&str>::new()
    );
    release.send(()).expect("release writer");
    assert!(holder.await.expect("holder task"));
    for _ in 0..400 {
        if !journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    task.await.expect("expiry loop");
    assert_eq!(
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first(),
        Some(&"abuse")
    );
    state.close().await;
}

const fn test_session() -> chatbot_provider::config::Session {
    chatbot_provider::config::Session {
        ttl: Duration::from_hours(24),
        max_count: 20,
        max_pinned: 10,
        max_list_size: 20,
        append_timeout: Duration::from_secs(3),
    }
}

#[tokio::test]
async fn state_expiry_removes_expired_nonces_on_its_first_pass() {
    let state = TempState::open().await;
    state
        .exec(
            "INSERT INTO iris_nonce (scope, nonce_key, expires_at, created_at) VALUES (?1, ?2, 1, 0)",
            vec![text("chatbotrs"), text(&"a".repeat(64))],
        )
        .await
        .expect("insert expired nonce");
    let audit = AuditLog::new(Arc::clone(&state.db), 500, Duration::from_hours(720));
    let session = test_session();
    let names: Vec<&str> = expiry_domains(audit.clone(), session, None)
        .iter()
        .map(Domain::name)
        .collect();
    assert_eq!(
        names,
        [
            "nonce", "catalog", "context", "session", "draw", "observed", "abuse", "audit"
        ]
    );
    state
        .exec(
            "INSERT INTO observed_image_context (scope_key, scope_id, payload, indexed_at_ms, stored_at, expires_at, valid_until) VALUES (X'00', ?1, X'00', 0, 0, 1, 1)",
            vec![sqlitedb::rusqlite::types::Value::Blob(vec![7; 32])],
        )
        .await
        .expect("insert expired observed image");
    let cancel = CancellationToken::new();
    let task = tokio::spawn(run_expiry(
        Arc::clone(&state.db),
        expiry_domains(audit, session, None),
        Duration::from_hours(1),
        cancel.clone(),
    ));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline
        && (count(&state.db, NONCE_ROWS).await != 0 || count(&state.db, OBSERVED_ROWS).await != 0)
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    task.await.expect("expiry loop");
    assert_eq!(count(&state.db, NONCE_ROWS).await, 0);
    assert_eq!(count(&state.db, OBSERVED_ROWS).await, 0);
    state.close().await;
}

const SESSION_ROWS: &str = "SELECT COUNT(*) FROM session_metadata";

async fn seed_stale_session(state: &TempState, room: &str, user: &str, seq: i64) {
    let session_id = chatbot_state::session::SessionId::generate()
        .expect("session id")
        .into_inner();
    state
        .exec(
            "INSERT INTO session_metadata(session_id, room_id, user_id, thread_id, seq, preview, turn_count, pinned, created_at, updated_at) VALUES (?1, ?2, ?3, '', ?4, '', 0, 0, 1000, 1000)",
            vec![
                text(&session_id),
                text(room),
                text(user),
                sqlitedb::rusqlite::types::Value::Integer(seq),
            ],
        )
        .await
        .expect("seed stale session");
}

#[tokio::test]
async fn state_expiry_session_domain_prunes_stale_rows_and_skips_locked_owner() {
    use chatbot_features::types::LockScope;
    use chatbot_features::userlock::InMemoryLocker;
    use chatbot_service::userlock::owner_lock_key;

    let state = TempState::open().await;
    seed_stale_session(&state, "room-1", "busy-user", 1).await;
    seed_stale_session(&state, "room-1", "idle-user", 1).await;
    let locker = InMemoryLocker::new();
    let key = owner_lock_key("room-1", "busy-user", LockScope::Ask).expect("lock key");
    let guard = locker
        .acquire(&key, Duration::ZERO)
        .expect("lock")
        .expect("held");
    let audit = AuditLog::new(Arc::clone(&state.db), 500, Duration::from_hours(720));
    let cancel = CancellationToken::new();
    let task = tokio::spawn(run_expiry(
        Arc::clone(&state.db),
        expiry_domains(audit, test_session(), Some(locker)),
        Duration::from_hours(1),
        cancel.clone(),
    ));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline && count(&state.db, SESSION_ROWS).await > 1 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel();
    task.await.expect("expiry loop");
    assert_eq!(count(&state.db, SESSION_ROWS).await, 1);
    drop(guard);
    state.close().await;
}

#[tokio::test]
async fn session_expiry_with_no_candidates_finishes_while_the_writer_is_occupied() {
    let state = TempState::open().await;
    let (holder, release) = hold_writer(Arc::clone(&state.db)).await;
    let audit = AuditLog::new(Arc::clone(&state.db), 500, Duration::from_hours(720));
    let domains = expiry_domains(audit, test_session(), None);
    let session = domains
        .iter()
        .find(|domain| domain.name() == "session")
        .expect("session");
    let result = super::super::loops::prune_domain(&state.db, session).await;
    release.send(()).expect("release writer");
    assert!(holder.await.expect("writer"));
    assert_eq!(result.expect("session scan"), 0);
    state.close().await;
}
