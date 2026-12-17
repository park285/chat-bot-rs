use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_state::inbox::{Outcome, WORKER_KIND};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::TempState;
use http::StatusCode;

use workercontract::{
    ExecutorSnapshot, QueueSnapshot, QueueTarget, QueueValues, Registration, SampleTime, Totals,
    WorkerTotals,
};

use super::super::{App, Drain, ProbeError};
use super::cert;
use super::support::{
    Clients, Dispatched, Harness, PATIENCE, body, h3_client, parts, send, settings, signed,
};

const INBOX_ROW: &str = "SELECT inbox.status, inbox.attempts, metadata.last_error FROM iris_webhook_inbox AS inbox JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id WHERE inbox.message_id = 'message:child-1'";

type Journal = Arc<Mutex<Vec<&'static str>>>;

fn drain(journal: &Journal, name: &'static str, fails: bool) -> Drain {
    let journal = Arc::clone(journal);
    Drain::new(name, move |_deadline| {
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(name);
        std::future::ready(if fails {
            Err(ProbeError::from("pool refused to stop"))
        } else {
            Ok(())
        })
    })
}

#[tokio::test]
async fn assembly_drains_run_in_order_and_failures_surface_on_close() {
    let journal: Journal = Arc::default();
    let drains = vec![
        drain(&journal, "bot", true),
        drain(&journal, "session compaction", false),
    ];
    let harness = Harness::start_with(|_| {}, |parts| parts.drains = drains).await;
    let app = &harness.app;
    let error = app
        .close(app.close_deadline())
        .await
        .expect_err("failing drain reported");
    assert!(
        error.to_string().contains("pool refused to stop"),
        "{error}"
    );
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["bot", "session compaction"]
    );
}

#[tokio::test]
async fn failed_start_still_closes_every_assembly_drain() {
    let journal: Journal = Arc::default();
    let directory = tempfile::tempdir().expect("temporary directory");
    let identity = cert::localhost(directory.path());
    let state = TempState::open().await;
    let dispatched = Arc::new(Dispatched::default());
    let mut parts = parts(
        &state.db,
        &dispatched,
        &Clients::default(),
        directory.path(),
    );
    parts
        .registry
        .register(Registration {
            worker_id: WORKER_KIND.to_owned(),
            queue_target: QueueTarget::Memory,
            per_job_deadline_validated: true,
            executor: Some(Box::new(|| Some(ExecutorSnapshot::default()))),
            queue: Some(Box::new(|| {
                QueueSnapshot::current(QueueValues::default(), SampleTime::now())
            })),
            totals: Totals::Snapshot(Box::new(WorkerTotals::default)),
        })
        .expect("claim the inbox worker id first");
    parts.drains = vec![
        drain(&journal, "bot", true),
        drain(&journal, "session compaction", false),
    ];
    let error = App::start(parts, settings(&identity))
        .await
        .err()
        .expect("duplicate inbox worker rejects the start");
    let message = error.to_string();
    assert!(
        message.contains("register webhook inbox worker"),
        "{message}"
    );
    assert!(
        message.contains("close bot: pool refused to stop"),
        "{message}"
    );
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["bot", "session compaction"]
    );
    state.close().await;
}

async fn inbox_row(db: &StateDb) -> (String, i64, String) {
    db.read(|connection| {
        connection
            .query_row(INBOX_ROW, [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(|source| sqlitedb::Error::Sqlite {
                action: "read inbox row",
                source,
            })
    })
    .await
    .expect("inbox row")
}

#[tokio::test]
async fn bot_drain_releases_children_the_inbox_waits_on_before_resources_close() {
    let harness = Harness::start_with(
        |_| {},
        |parts| {
            parts.dispatcher.defer_children();
            let dispatcher = Arc::clone(&parts.dispatcher);
            parts.drains = vec![Drain::new("bot", move |_deadline| {
                dispatcher.finish_children(Outcome::Shutdown);
                std::future::ready(Ok(()))
            })];
        },
    )
    .await;
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let request = signed(&authority, "child-1", body("child-1", "hello"));
    assert_eq!(send(&client, request).await.status, StatusCode::OK);
    assert_eq!(harness.dispatched.wait_for(1).await, ["message:child-1"]);
    client.close().await;
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
    let reopened = harness.state.reopen().await;
    assert_eq!(
        inbox_row(&reopened).await,
        ("pending".to_owned(), 1, "shutdown".to_owned())
    );
    reopened.close().await.expect("close reopened state");
}

#[tokio::test]
async fn child_lanes_stop_starting_jobs_before_the_inbox_waits_for_running_parents() {
    let quiesced = Arc::new(AtomicBool::new(false));
    let hook = Arc::clone(&quiesced);
    let harness = Harness::start_with(
        |_| {},
        |parts| {
            parts.drains = vec![
                Drain::new("bot", |_deadline| std::future::ready(Ok(())))
                    .quiescing(move || hook.store(true, Ordering::SeqCst)),
            ];
        },
    )
    .await;
    let gate = harness.dispatched.hold();
    let addresses = harness.app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let request = signed(&authority, "child-1", body("child-1", "hello"));
    assert_eq!(send(&client, request).await.status, StatusCode::OK);
    assert_eq!(harness.dispatched.wait_for(1).await, ["message:child-1"]);
    client.close().await;
    let release = async {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while !quiesced.load(Ordering::SeqCst) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        gate.notify_one();
    };
    let (closed, ()) = tokio::join!(harness.app.close(harness.app.close_deadline()), release);
    closed.expect("close app");
    let reopened = harness.state.reopen().await;
    assert_eq!(inbox_row(&reopened).await.0, "completed");
    reopened.close().await.expect("close reopened state");
}

#[tokio::test]
async fn failed_start_quiesces_child_lanes_before_closing_the_inbox() {
    let journal: Journal = Arc::default();
    let directory = tempfile::tempdir().expect("temporary directory");
    let identity = cert::localhost(directory.path());
    let state = TempState::open().await;
    let dispatched = Arc::new(Dispatched::default());
    let mut parts = parts(
        &state.db,
        &dispatched,
        &Clients::default(),
        directory.path(),
    );
    parts
        .registry
        .register(Registration {
            worker_id: WORKER_KIND.to_owned(),
            queue_target: QueueTarget::Memory,
            per_job_deadline_validated: true,
            executor: Some(Box::new(|| Some(ExecutorSnapshot::default()))),
            queue: Some(Box::new(|| {
                QueueSnapshot::current(QueueValues::default(), SampleTime::now())
            })),
            totals: Totals::Snapshot(Box::new(WorkerTotals::default)),
        })
        .expect("claim the inbox worker id first");
    let hook = Arc::clone(&journal);
    parts.drains = vec![drain(&journal, "bot", false).quiescing(move || {
        hook.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push("quiesce");
    })];
    App::start(parts, settings(&identity))
        .await
        .err()
        .expect("duplicate inbox worker rejects the start");
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["quiesce", "bot"]
    );
    state.close().await;
}

#[tokio::test]
async fn cancelled_reader_bounds_close_until_a_retry_reaps_it() {
    use std::time::Duration;
    use tokio::time::{Instant, timeout};
    let harness = Harness::start(|_| {}).await;
    let db = Arc::clone(&harness.state.db);
    let (started, wait) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let reader = tokio::spawn(async move {
        db.read(move |c| {
            let mut s = c.prepare("SELECT * FROM chatbot_state_origin")?;
            let mut rs = s.query([])?;
            assert!(rs.next()?.is_some());
            started.send(()).expect("reader");
            held.recv_timeout(PATIENCE).expect("reader");
            Ok::<_, sqlitedb::Error>(())
        })
        .await
    });
    wait.await.expect("reader");
    reader.abort();
    let start = Instant::now();
    let deadline = start + Duration::from_millis(400);
    let mut close = Box::pin(harness.app.close(deadline));
    let result = timeout(Duration::from_millis(1500), &mut close)
        .await
        .expect("bounded shutdown");
    let error = result.expect_err("a detached reader is still using the state database");
    assert!(error.to_string().contains("state database"), "{error}");
    assert!(!harness.clients.valkey.closed.load(Ordering::SeqCst));
    release.send(()).expect("release reader");
    harness
        .app
        .close(Instant::now() + PATIENCE)
        .await
        .expect("retry joins state close");
    assert!(harness.clients.valkey.closed.load(Ordering::SeqCst));
}
