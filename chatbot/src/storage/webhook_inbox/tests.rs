mod admission;
mod candidates;
mod claim;
mod maintenance;
mod recovery;
mod resolution;
mod settle;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use iris_client::webhook::{Message, WebhookRequest, decode_message};
use sqlitedb::rusqlite::types::Value;
use tokio_util::bytes::Bytes;

use super::{
    AdmitError, Admitted, BoxError, ClaimResult, DrawEvidence, Error, InboxPolicy, Item,
    PartitionResolver, RecoveryReconciler, Repository, Settlement, Transition,
};
use crate::storage::statedb::{Tx, unix_ms};
use crate::tests::support::{TempState, text};

const POLICY: InboxPolicy = InboxPolicy {
    lease: Duration::from_secs(30),
    terminal_retention: Duration::from_hours(192),
};

const ROW_SQL: &str = "SELECT inbox.status, inbox.attempts, inbox.terminal_reason, metadata.last_error, metadata.retry_scheduled FROM iris_webhook_inbox AS inbox JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id WHERE inbox.message_id = ?1";

#[derive(Default)]
struct Draws {
    evidence: Mutex<DrawEvidence>,
    unavailable: AtomicBool,
}

impl Draws {
    fn record(&self, id: &str, state: &str) {
        self.evidence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .states
            .insert(format!("message:{id}"), state.to_owned());
    }

    fn block(&self, id: &str) {
        self.evidence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .blocked
            .push(format!("message:{id}"));
    }
}

impl RecoveryReconciler for Draws {
    fn reconcile_inbox_draws(
        &self,
        _tx: &Tx<'_>,
        _message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err("draw ledger unavailable".into());
        }
        Ok(self
            .evidence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    status: String,
    attempts: i64,
    terminal_reason: Option<String>,
    last_error: String,
    retry_scheduled: bool,
}

impl Row {
    fn pending(attempts: i64, last_error: &str, retry_scheduled: bool) -> Self {
        Self {
            status: "pending".to_owned(),
            attempts,
            terminal_reason: None,
            last_error: last_error.to_owned(),
            retry_scheduled,
        }
    }

    fn terminal(status: &str, reason: Option<&str>, attempts: i64, last_error: &str) -> Self {
        Self {
            status: status.to_owned(),
            attempts,
            terminal_reason: reason.map(str::to_owned),
            last_error: last_error.to_owned(),
            retry_scheduled: false,
        }
    }
}

fn unpartitioned(_: &Message) -> Option<String> {
    None
}

struct Fixture {
    state: TempState,
    repo: Repository,
    draws: Arc<Draws>,
}

impl Fixture {
    async fn open() -> Self {
        Self::build(unpartitioned, |repo| repo).await
    }

    async fn partitioned(resolver: PartitionResolver) -> Self {
        Self::build(resolver, |repo| repo).await
    }

    async fn configured(configure: impl FnOnce(Repository) -> Repository) -> Self {
        Self::build(unpartitioned, configure).await
    }

    async fn build(
        resolver: PartitionResolver,
        configure: impl FnOnce(Repository) -> Repository,
    ) -> Self {
        let state = TempState::open().await;
        let draws = Arc::new(Draws::default());
        let repo = Repository::new(Arc::clone(&state.db), POLICY, draws.clone(), resolver)
            .expect("valid inbox policy");
        Self {
            repo: configure(repo),
            state,
            draws,
        }
    }

    async fn admit(&self, request: &WebhookRequest) -> Result<Admitted, AdmitError> {
        let body = body(request);
        self.repo.admit(&message(&body), &body, None).await
    }

    async fn admit_in(&self, id: &str, thread: &str) {
        let admitted = self
            .admit(&request(id, thread))
            .await
            .expect("admit webhook");
        assert_eq!(admitted, Admitted::Accepted);
    }

    async fn claim(&self, limit: usize) -> ClaimResult {
        self.repo.claim(limit).await.expect("claim webhook inbox")
    }

    async fn claim_one(&self) -> Item {
        let mut claimed = self.claim(1).await;
        assert_eq!(claimed.items.len(), 1, "{claimed:?}");
        claimed.items.remove(0)
    }

    async fn settle(&self, item: &Item, settlement: Settlement<'_>) -> Transition {
        self.repo
            .settle(item, settlement, None)
            .await
            .expect("settle webhook inbox item")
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
                            retry_scheduled: row.get(4)?,
                        })
                    })
                    .map_err(Error::sql("read test row"))
            })
            .await
            .expect("read inbox row")
    }

    async fn scalar<T: sqlitedb::rusqlite::types::FromSql + Send + 'static>(
        &self,
        sql: &'static str,
    ) -> T {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, [], |row| row.get(0))
                    .map_err(Error::sql("read test scalar"))
            })
            .await
            .expect("read scalar")
    }

    async fn count(&self, sql: &'static str) -> i64 {
        self.scalar(sql).await
    }

    async fn exec(&self, sql: &str, args: Vec<Value>) -> usize {
        self.state
            .exec(sql, args)
            .await
            .expect("execute test statement")
    }

    async fn fail_commits_after(&self, event: &str) {
        self.exec(
            "CREATE TABLE commit_probe_parent (id INTEGER PRIMARY KEY)",
            Vec::new(),
        )
        .await;
        self.exec(
            "CREATE TABLE commit_probe (parent_id INTEGER REFERENCES commit_probe_parent (id) DEFERRABLE INITIALLY DEFERRED)",
            Vec::new(),
        )
        .await;
        let trigger = format!(
            "CREATE TRIGGER commit_probe_trigger AFTER {event} ON iris_webhook_inbox BEGIN INSERT INTO commit_probe (parent_id) VALUES (1); END"
        );
        self.exec(&trigger, Vec::new()).await;
    }

    async fn allow_commits(&self) {
        self.exec("DROP TRIGGER commit_probe_trigger", Vec::new())
            .await;
    }

    async fn shift(&self, column: &str, by_ms: i64) {
        let sql = format!("UPDATE iris_webhook_inbox SET {column} = ?1 WHERE {column} IS NOT NULL");
        self.exec(&sql, vec![Value::Integer(now_ms() - by_ms)])
            .await;
    }

    async fn close(self) {
        self.state.close().await;
    }
}

fn request(id: &str, thread: &str) -> WebhookRequest {
    WebhookRequest {
        message_id: id.to_owned(),
        text: "hello".to_owned(),
        room: "room".to_owned(),
        sender: "sender".to_owned(),
        user_id: "user-1".to_owned(),
        thread_id: thread.to_owned(),
        ..WebhookRequest::default()
    }
}

fn body(request: &WebhookRequest) -> Bytes {
    serde_json::to_vec(request)
        .expect("encode webhook request")
        .into()
}

fn message(body: &[u8]) -> Message {
    decode_message(body).expect("decode webhook request")
}

fn now_ms() -> i64 {
    unix_ms(SystemTime::now())
}

fn message_id(id: &str) -> Value {
    text(&format!("message:{id}"))
}
