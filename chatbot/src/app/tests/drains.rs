use std::assert_matches;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_inbox::{Outcome, WORKER_KIND};
use chatbot_observability::health::ProbeError;
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::TempState;
use http::StatusCode;

use workercontract::{
    ExecutorSnapshot, QueueSnapshot, QueueTarget, QueueValues, Registration, SampleTime, Totals,
    WorkerTotals,
};

use super::super::{App, Drain};
use super::cert;
use super::support::{
    Clients, Dispatched, Harness, PATIENCE, body, h3_client, parts, send, settings, signed,
};

const INBOX_ROW: &str = "SELECT inbox.status, inbox.attempts, metadata.last_error FROM iris_webhook_inbox AS inbox JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id WHERE inbox.message_id = ?1";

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
async fn a_failed_quiesce_does_not_start_worker_drains_or_close_clients() {
    let journal = Journal::default();
    let attempts = Arc::new(AtomicUsize::new(0));
    let confirmed = Arc::new(tokio::sync::Notify::new());
    let bot = drain(&journal, "bot", false).quiescing({
        let attempts = Arc::clone(&attempts);
        let confirmed = Arc::clone(&confirmed);
        move || {
            assert_ne!(
                attempts.fetch_add(1, Ordering::SeqCst),
                0,
                "child start fence failed"
            );
            confirmed.notify_one();
        }
    });
    let (harness, gate) = buffered_partition(bot).await;
    let app = &harness.app;
    let failure = app
        .close(app.close_deadline())
        .await
        .expect_err("quiesce failed");
    assert!(
        failure.to_string().contains("child start fence failed"),
        "{failure}"
    );
    assert!(
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    );
    assert!(!harness.clients.iris.closed.load(Ordering::SeqCst));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(inbox_row(&harness.state.db).await.0, "processing");
    assert_eq!(
        message_row(&harness.state.db, "message:child-2").await,
        ("pending".to_owned(), 0, String::new())
    );
    assert_eq!(harness.dispatched.ids(), ["message:child-1"]);
    let release = async {
        tokio::time::timeout(PATIENCE, confirmed.notified())
            .await
            .expect("failed fence was not cached");
        gate.notify_one();
    };
    let (first, second, ()) = tokio::join!(
        app.close(app.close_deadline()),
        app.close(app.close_deadline()),
        release
    );
    first.expect("retry");
    second.expect("concurrent retry");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    let reopened = harness.state.reopen().await;
    assert_eq!(inbox_row(&reopened).await.0, "completed");
    reopened.close().await.expect("close reopened state");
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["bot"]
    );
    assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
}

async fn buffered_partition(bot: Drain) -> (Harness, Arc<tokio::sync::Notify>) {
    let harness = Harness::start_with(
        |settings| {
            settings.inbox.max_attempts = 1;
            settings.inbox.attempt_timeout = PATIENCE * 4;
            settings.inbox.processing_lease = PATIENCE * 12;
        },
        |parts| parts.drains = vec![bot],
    )
    .await;
    let app = &harness.app;
    let gate = harness.dispatched.hold();
    let addresses = app.listen().await.expect("listen");
    let client = h3_client(&harness.identity, addresses.h3);
    let authority = format!("localhost:{}", addresses.h3.port());
    let request = signed(&authority, "child-1", body("child-1", "hello"));
    assert_eq!(send(&client, request).await.status, StatusCode::OK);
    assert_eq!(harness.dispatched.wait_for(1).await, ["message:child-1"]);
    let mut second: iris_client::webhook::WebhookRequest =
        serde_json::from_slice(&body("child-2", "hello")).expect("second webhook");
    second.user_id = "user-2".to_owned();
    second.room = "other-room".to_owned();
    let request = signed(
        &authority,
        "child-2",
        serde_json::to_vec(&second).expect("encode"),
    );
    assert_eq!(send(&client, request).await.status, StatusCode::OK);
    tokio::time::timeout(PATIENCE, async {
        while app.inbox.diagnostics().local_buffered_depth != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("second partition waiting");
    assert_eq!(message_row(&harness.state.db, "message:child-2").await.1, 1);
    client.close().await;
    (harness, gate)
}

#[tokio::test]
async fn failed_quiesce_stops_admission_before_the_release_wait_can_be_cancelled() {
    use iris_client::webhook::{MessageAdmitter, decode_message};
    use tokio_util::bytes::Bytes;

    let failed = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&failed);
    let first = AtomicBool::new(true);
    let bot = drain(&Journal::default(), "bot", false).quiescing(move || {
        if first.swap(false, Ordering::SeqCst) {
            signal.notify_one();
            panic!("child start fence failed");
        }
    });
    let (harness, gate) = buffered_partition(bot).await;
    let app = &harness.app;
    {
        let mut close = std::pin::pin!(app.close(app.close_deadline()));
        tokio::select! {
            biased;
            () = failed.notified() => {}
            result = &mut close => panic!("missing fence failure: {result:?}"),
        }
        tokio::select! {
            biased;
            result = &mut close => panic!("buffered claim still held: {result:?}"),
            () = std::future::ready(()) => {}
        }
    }
    let body = Bytes::from(body("after", "hello"));
    let message = decode_message(&body).expect("decode");
    let error = app
        .inbox
        .admit_message(&message, &body)
        .await
        .expect_err("stopped");
    assert_matches!(
        error.downcast_ref(),
        Some(chatbot_inbox::AdmitFailure::Stopped)
    );
    gate.notify_one();
    app.close(app.close_deadline()).await.expect("retry");
    assert_eq!(harness.dispatched.ids(), ["message:child-1"]);
    let reopened = harness.state.reopen().await;
    assert_eq!(message_row(&reopened, "message:child-2").await.1, 0);
    reopened.close().await.expect("close reopened state");
}

#[tokio::test]
async fn failed_refunds_survive_close_retries_without_blocking_cleanup() {
    for fail_first in [false, true] {
        let journal = Journal::default();
        let first = AtomicBool::new(fail_first);
        let bot = drain(&journal, "bot", false).quiescing(move || {
            assert!(
                !first.swap(false, Ordering::SeqCst),
                "child start fence failed"
            );
        });
        let (harness, _gate) = buffered_partition(bot).await;
        let app = &harness.app;
        let rotate = "UPDATE iris_webhook_inbox SET claim_token='replacement' WHERE message_id='message:child-2'";
        assert_eq!(harness.state.exec(rotate, vec![]).await.expect("rotate"), 1);
        if fail_first {
            let error = app
                .close(app.close_deadline())
                .await
                .expect_err("quiesce failed");
            let message = error.to_string();
            assert!(message.contains("child start fence failed"), "{message}");
            assert!(
                message.contains("failed to settle buffered webhook claims"),
                "{message}"
            );
            assert!(!harness.clients.iris.closed.load(Ordering::SeqCst));
        }
        for _ in 0..2 {
            let error = app
                .close(app.close_deadline())
                .await
                .expect_err("claim lost");
            assert!(
                error
                    .to_string()
                    .contains("failed to settle buffered webhook claims"),
                "{error}"
            );
            assert!(harness.clients.iris.closed.load(Ordering::SeqCst));
            assert!(harness.clients.valkey.closed.load(Ordering::SeqCst));
        }
        assert_eq!(harness.dispatched.ids(), ["message:child-1"]);
        assert_eq!(
            *journal.lock().unwrap_or_else(PoisonError::into_inner),
            ["bot"]
        );
    }
}

struct PanicOnDrop(&'static str, Journal);

impl PanicOnDrop {
    fn record(&self) {
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.0);
    }
}

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "{} dropped", self.0);
    }
}

#[tokio::test]
async fn startup_cleanup_keeps_close_failures_when_dropping_the_hook_panics() {
    let cases = [
        Drain::new(
            "factory failed",
            |_| -> std::future::Ready<Result<(), ProbeError>> { panic!("factory failed") },
        ),
        Drain::new("poll failed", |_| async {
            tokio::task::yield_now().await;
            panic!("poll failed")
        }),
        Drain::new("close failed", |_| {
            std::future::ready(Err("close failed".into()))
        }),
    ];
    for drain in cases {
        let cause = drain.name();
        let hook = PanicOnDrop("hook", Journal::default());
        let error = drain
            .quiescing(move || hook.record())
            .close_after_start_failure(tokio::time::Instant::now() + PATIENCE)
            .await
            .expect_err("close and hook drop failed");
        assert!(error.to_string().contains("hook dropped"), "{error}");
        let prior = error.source().expect("retained close error");
        assert!(prior.to_string().contains(cause), "{prior}");
    }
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
    let factory = PanicOnDrop("factory", Arc::clone(&journal));
    let hook = PanicOnDrop("hook", Arc::clone(&journal));
    parts.drains = vec![
        drain(&journal, "bot", true),
        Drain::new(
            "factory panic",
            |_| -> std::future::Ready<Result<(), ProbeError>> { panic!("drain creation failed") },
        ),
        Drain::new("late panic", |_| async {
            tokio::task::yield_now().await;
            panic!("drain failed")
        }),
        Drain::new("factory drop", move |_| {
            factory.record();
            std::future::ready(Ok(()))
        }),
        Drain::new("hook drop", |_| std::future::ready(Ok(()))).quiescing(move || {
            hook.record();
        }),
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
    assert!(message.contains("close factory panic:"), "{message}");
    assert!(message.contains("drain creation failed"), "{message}");
    assert!(message.contains("close late panic:"), "{message}");
    assert!(message.contains("drain failed"), "{message}");
    assert!(
        message.contains("close factory drop: close task panicked: factory dropped"),
        "{message}"
    );
    assert!(
        message.contains("close hook drop: close task panicked: hook dropped"),
        "{message}"
    );
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["hook", "bot", "factory", "session compaction"]
    );
    state.close().await;
}

async fn inbox_row(db: &StateDb) -> (String, i64, String) {
    message_row(db, "message:child-1").await
}

async fn message_row(db: &StateDb, id: &'static str) -> (String, i64, String) {
    db.read(move |connection| {
        connection
            .query_row(INBOX_ROW, [id], |row| {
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
    let consumer = Arc::downgrade(&dispatched);
    drop(dispatched);
    parts.drains = vec![
        drain(&journal, "first", false).quiescing(|| panic!("fence failed")),
        drain(&journal, "bot", false).quiescing(move || {
            hook.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push("quiesce");
        }),
    ];
    let failure = App::start(parts, settings(&identity))
        .await
        .err()
        .expect("duplicate inbox worker rejects the start");
    let message = failure.to_string();
    assert!(
        message.contains("register webhook inbox worker"),
        "{message}"
    );
    assert!(
        message.contains("first: quiesce child jobs: fence failed"),
        "{message}"
    );
    assert!(
        consumer.upgrade().is_none(),
        "consumer still owns the dispatcher"
    );
    assert_eq!(
        *journal.lock().unwrap_or_else(PoisonError::into_inner),
        ["quiesce", "first", "bot"]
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

#[tokio::test]
async fn startup_cleanup_consumes_a_recursively_panicking_payload_once() {
    struct Recursive;
    impl Drop for Recursive {
        fn drop(&mut self) {
            std::panic::panic_any(Self);
        }
    }
    let drain = Drain::new("recursive", |_| async { std::panic::panic_any(Recursive) });
    let error = drain
        .close_after_start_failure(tokio::time::Instant::now() + PATIENCE)
        .await
        .expect_err("panic");
    assert!(error.to_string().contains("panic dropping payload"));
}
