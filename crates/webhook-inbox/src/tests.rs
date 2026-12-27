mod admission;
mod children;
mod diagnostics;
mod dispatch;
mod finalize;
mod maintenance;
mod outcome;
mod processing;
mod runtime;
mod shutdown;
mod supervise;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use chatbot_observability::analytics::{self, Observation, Recorder};
use iris_client::webhook::{Message, WebhookRequest, decode_message};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use tokio::sync::{mpsc as channel, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use super::shared::Shared;
use super::{Diagnostics, DispatchGate, Dispatcher, Inbox, Job, Parts, Settings};
use chatbot_state::storage::statedb::Tx;
use chatbot_state::storage::webhook_inbox::{
    Admitted, BoxError, DrawEvidence, Error, InboxPolicy, Item, RecoveryReconciler, Repository,
};
use chatbot_state::testsupport::logs::Logs;
use chatbot_state::testsupport::{TempState, text};

const POLICY: InboxPolicy = InboxPolicy {
    lease: Duration::from_secs(30),
    terminal_retention: Duration::from_hours(192),
};
const PATIENCE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(5);
const STALE: &str = "inbox age exceeded";
const ROW_SQL: &str = "SELECT inbox.status, inbox.attempts, inbox.terminal_reason, metadata.last_error FROM iris_webhook_inbox AS inbox JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id WHERE inbox.message_id = ?1";
const PAYLOAD_SQL: &str = "SELECT payload FROM iris_webhook_inbox WHERE message_id = ?1";
const STATUS_COUNT_SQL: &str = "SELECT count(*) FROM iris_webhook_inbox WHERE status = ?1";

fn open_gate() -> Arc<DispatchGate> {
    let gate = Arc::new(DispatchGate::default());
    gate.update(Some(Instant::now() + Duration::from_hours(1)));
    gate
}

fn settings() -> Settings {
    Settings {
        workers: 1,
        queue_size: 2,
        job_timeout: Duration::from_secs(15),
        max_queue_age: Duration::from_secs(10),
        cleanup_timeout: Duration::from_secs(2),
        finalize_concurrency: 1,
        finalize_capacity: 3,
        poll_interval: Duration::from_millis(5),
        claim_batch_size: 2,
        retry_base_delay: Duration::from_hours(1),
        max_attempts: 3,
        prune_interval: Duration::from_mins(1),
        prune_batch_size: 100,
        prune_max_batches: 2,
        admit_timeout: Duration::from_secs(5),
    }
}

fn user_partition(message: &Message) -> Option<String> {
    let user = message.json.user_id.trim();
    (!user.is_empty()).then(|| format!("{user}\x1fstandard"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Draws {
    evidence: Mutex<DrawEvidence>,
    calls: AtomicUsize,
    failing_from: Mutex<Option<usize>>,
}

impl Draws {
    fn record(&self, id: &str, state: &str) {
        lock(&self.evidence)
            .states
            .insert(format!("message:{id}"), state.to_owned());
    }

    fn fail_from(&self, call: usize) {
        *lock(&self.failing_from) = Some(call);
    }
}

impl RecoveryReconciler for Draws {
    fn reconcile_inbox_draws(
        &self,
        _tx: &Tx<'_>,
        _message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if lock(&self.failing_from).is_some_and(|from| call >= from) {
            return Err("draw ledger unavailable".into());
        }
        Ok(lock(&self.evidence).clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    status: String,
    attempts: i64,
    terminal_reason: Option<String>,
    last_error: String,
}

impl Row {
    fn pending(attempts: i64, last_error: &str) -> Self {
        Self::terminal("pending", None, attempts, last_error)
    }

    fn terminal(status: &str, reason: Option<&str>, attempts: i64, last_error: &str) -> Self {
        Self {
            status: status.to_owned(),
            attempts,
            terminal_reason: reason.map(str::to_owned),
            last_error: last_error.to_owned(),
        }
    }

    fn completed() -> Self {
        Self::terminal("completed", None, 1, "")
    }

    fn dead(reason: &str) -> Self {
        Self::terminal("manual_review", Some(reason), 1, reason)
    }

    fn stale(attempts: i64) -> Self {
        Self::terminal("completed", Some(STALE), attempts, STALE)
    }
}

#[derive(Default)]
struct Observed(Mutex<Vec<Observation>>);

impl Observed {
    fn taken(&self) -> Vec<Observation> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn outcomes(&self) -> Vec<Option<analytics::Outcome>> {
        self.taken()
            .into_iter()
            .map(|observation| observation.outcome)
            .collect()
    }
}

impl Recorder for Observed {
    fn record(&self, observation: Observation) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(observation);
    }
}

struct Fixture {
    state: TempState,
    repo: Arc<Repository>,
    draws: Arc<Draws>,
    observed: Arc<Observed>,
}

impl Fixture {
    async fn open() -> Self {
        Self::with_policy(POLICY).await
    }

    async fn with_policy(policy: InboxPolicy) -> Self {
        let state = TempState::open().await;
        let draws = Arc::new(Draws::default());
        let reconciler: Arc<dyn RecoveryReconciler> = draws.clone();
        let repo = Repository::new(Arc::clone(&state.db), policy, reconciler, user_partition)
            .expect("valid inbox policy");
        Self {
            state,
            repo: Arc::new(repo),
            draws,
            observed: Arc::default(),
        }
    }

    async fn admit(&self, id: &str, thread: &str) {
        let body = body(id, thread);
        let admitted = self
            .repo
            .admit(&message(&body), &body, None)
            .await
            .expect("admit webhook");
        assert_eq!(admitted, Admitted::Accepted);
    }

    async fn claim_one(&self) -> Item {
        let mut claimed = self.repo.claim(1).await.expect("claim webhook");
        assert_eq!(claimed.items.len(), 1, "{claimed:?}");
        claimed.items.remove(0)
    }

    async fn row(&self, id: &str) -> Row {
        let message_id = format!("message:{id}");
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(ROW_SQL, [message_id], |row| {
                        Ok(Row {
                            status: row.get(0)?,
                            attempts: row.get(1)?,
                            terminal_reason: row.get(2)?,
                            last_error: row.get(3)?,
                        })
                    })
                    .map_err(|source| Error::Sql("read test row", source))
            })
            .await
            .expect("read inbox row")
    }

    async fn payload(&self, id: &str) -> String {
        let message_id = format!("message:{id}");
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(PAYLOAD_SQL, [message_id], |row| row.get(0))
                    .map_err(|source| Error::Sql("read test payload", source))
            })
            .await
            .expect("read inbox payload")
    }

    async fn settled(&self, id: &str, want: &Row) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let row = self.row(id).await;
            if row == *want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "row {id} = {row:?}, want {want:?}"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    async fn statuses(&self, status: &'static str) -> i64 {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(STATUS_COUNT_SQL, [status], |row| row.get(0))
                    .map_err(|source| Error::Sql("count test rows", source))
            })
            .await
            .expect("count inbox rows")
    }

    async fn backdate(&self, id: &str, column: &str, by: Duration) {
        self.stamp(id, column, std::time::SystemTime::now() - by)
            .await;
    }

    async fn postdate(&self, id: &str, column: &str, by: Duration) {
        self.stamp(id, column, std::time::SystemTime::now() + by)
            .await;
    }

    async fn stamp(&self, id: &str, column: &str, at: std::time::SystemTime) {
        let sql = format!("UPDATE iris_webhook_inbox SET {column} = ?1 WHERE message_id = ?2");
        let at = chatbot_state::storage::statedb::unix_ms(at);
        let args = vec![Value::Integer(at), text(&format!("message:{id}"))];
        let updated = self.state.exec(&sql, args).await.expect("backdate row");
        assert_eq!(updated, 1, "{id}");
    }

    fn shared(&self, settings: Settings) -> Arc<Shared> {
        Shared::new(
            Arc::clone(&self.repo),
            self.observed.clone(),
            settings,
            &CancellationToken::new(),
            open_gate(),
        )
    }

    fn start<D: Dispatcher>(&self, dispatcher: D, settings: Settings) -> Running {
        self.start_when(dispatcher, settings, open_gate())
    }

    fn start_when<D: Dispatcher>(
        &self,
        dispatcher: D,
        settings: Settings,
        dispatch_ready: Arc<DispatchGate>,
    ) -> Running {
        let parent = CancellationToken::new();
        let parts = Parts {
            repo: Arc::clone(&self.repo),
            dispatcher: Arc::new(dispatcher),
            analytics: self.observed.clone(),
            dispatch_ready,
        };
        let inbox = Inbox::start(parts, settings, &parent).expect("start inbox");
        Running { inbox, parent }
    }

    async fn hold_writer(&self) -> Held {
        let (release, wait) = mpsc::channel::<()>();
        let (held, entered) = oneshot::channel::<()>();
        let db = Arc::clone(&self.state.db);
        let done = tokio::spawn(async move {
            db.write(WriteOptions::default(), move |_| {
                held.send(()).ok();
                wait.recv().ok();
                Ok::<(), Error>(())
            })
            .await
            .expect("hold writer");
        });
        entered.await.expect("writer held");
        Held { release, done }
    }

    async fn close(self) {
        self.state.close().await;
    }
}

struct Held {
    release: mpsc::Sender<()>,
    done: JoinHandle<()>,
}

impl Held {
    async fn release(self) {
        self.release.send(()).ok();
        self.done.await.expect("writer released");
    }
}

struct Running {
    inbox: Inbox,
    parent: CancellationToken,
}

impl Running {
    async fn close(&self) {
        self.inbox
            .close(Instant::now() + PATIENCE)
            .await
            .expect("close inbox");
        self.inbox
            .settled(Instant::now() + PATIENCE)
            .await
            .expect("settle inbox children");
        assert_released(&self.inbox.shared);
    }
}

fn assert_released(shared: &Shared) {
    let capacity = &shared.capacity;
    let counters = (
        capacity.queued.load(Ordering::SeqCst),
        capacity.reserved.load(Ordering::SeqCst),
        shared.diagnostics().local_buffered_depth,
        shared
            .executor
            .snapshot(std::time::Instant::now())
            .in_flight,
    );
    assert_eq!(
        counters,
        (0, 0, 0, 0),
        "queued, reserved, buffered, in flight"
    );
    let permits = (
        shared.workers.available_permits(),
        shared.finalizers.available_permits(),
    );
    let settings = &shared.settings;
    assert_eq!(
        permits,
        (settings.workers, settings.finalize_concurrency),
        "worker and finalizer permits"
    );
}

fn settlements(diagnostics: &Diagnostics) -> u64 {
    diagnostics.transitions.iter().map(|(_, count)| count).sum()
}

struct Handler<F>(F);

impl<F, Fut> Dispatcher for Handler<F>
where
    F: Fn(Job) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    fn dispatch(&self, job: Job) -> impl Future<Output = ()> + Send {
        (self.0)(job)
    }
}

fn recorder() -> (impl Dispatcher, channel::UnboundedReceiver<Job>) {
    let (sender, jobs) = channel::unbounded_channel();
    let handler = Handler(move |job: Job| {
        sender.send(job).ok();
        std::future::ready(())
    });
    (handler, jobs)
}

type Gate = (Job, oneshot::Sender<()>);

fn gated() -> (impl Dispatcher, channel::UnboundedReceiver<Gate>) {
    let (sender, starts) = channel::unbounded_channel();
    let handler = Handler(move |job: Job| {
        let sender = sender.clone();
        async move {
            let (release, wait) = oneshot::channel();
            sender.send((job, release)).ok();
            wait.await.ok();
        }
    });
    (handler, starts)
}

async fn next<T>(receiver: &mut channel::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(PATIENCE, receiver.recv())
        .await
        .expect("timed out waiting for the handler")
        .expect("handler channel closed")
}

async fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(POLL).await;
    }
}

fn body(id: &str, thread: &str) -> Bytes {
    let request = WebhookRequest {
        message_id: id.to_owned(),
        text: "hello".to_owned(),
        room: "room".to_owned(),
        sender: "sender".to_owned(),
        user_id: "user-1".to_owned(),
        thread_id: thread.to_owned(),
        ..WebhookRequest::default()
    };
    serde_json::to_vec(&request)
        .expect("encode webhook request")
        .into()
}

fn message(body: &[u8]) -> Message {
    decode_message(body).expect("decode webhook request")
}
