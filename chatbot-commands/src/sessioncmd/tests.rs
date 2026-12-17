mod commands;
mod delete;
mod list;
mod prune;
mod resolve;
mod target;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_features::types::{LockScope, Locker, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_features::usage;
use chatbot_state::messages;
use chatbot_state::session::{
    Catalog, MetadataRepo, SessionError, SessionId, SessionMetadata, SessionOwner,
};
use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::{FromSql, Value};

use super::{Controller, Limits, Runtime, Stores};

const MESSAGES: &str = r#"
bot:
  session:
    load_done: "loaded {Seq}"
    new_done: "new {Seq}"
    delete_done: "deleted {Seq}"
    pin_done: "pinned {Seq}"
    unpin_done: "unpinned {Seq}"
    list_header: "header\n"
    list_footer: "\nfooter"
    list_empty: "empty"
    errors:
      unavailable: "session_unavailable"
      delete_retry_required: "delete_retry_required"
      not_found: "session_not_found"
      invalid_number: "invalid_number"
      load_failed: "load_failed"
      pinned_limit: "pinned_limit {Max}"
      max_count: "max_count {Max}"
      list_failed: "list_failed"
  errors:
    session_reset_failed: "reset_failed"
  reset:
    done: "reset_done"
"#;

const ROOM: &str = "room1";
const USER: &str = "user1";
const LIMITS: Limits = Limits {
    max_count: 0,
    max_list: 20,
    max_pinned: 10,
};

type Sent = (String, &'static str);
type Held = (LockScope, String);

#[derive(Default)]
struct FakeRuntime {
    replies: Mutex<Vec<Sent>>,
    locks: Mutex<Vec<Held>>,
    refused: Mutex<Vec<LockScope>>,
}

impl PolicyReplier for FakeRuntime {
    fn send_reply_with_policy(
        &self,
        _context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((message.to_owned(), policy.failure_log));
        std::future::ready(true)
    }
}

impl Runtime for FakeRuntime {}

impl Locker for FakeRuntime {
    type Guard = ();

    fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        _ttl: Duration,
    ) -> impl Future<Output = Option<()>> + Send {
        self.locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((scope, context.active_session_id.clone()));
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        std::future::ready((!refused.contains(&scope)).then_some(()))
    }
}

struct Fixture {
    state: TempState,
    controller: Controller<FakeRuntime>,
}

impl Fixture {
    async fn open(limits: Limits) -> Self {
        let state = TempState::open().await;
        let db = Arc::clone(&state.db);
        let stores = Stores {
            catalog: Arc::new(Catalog::new(Arc::clone(&db), Duration::from_hours(1))),
            metadata: Arc::new(MetadataRepo::new(Arc::clone(&db))),
            replies: usage::Repository::new(Arc::clone(&db)),
            db,
        };
        let catalog = messages::Catalog::from_yaml(MESSAGES).expect("messages");
        let controller = Controller::new(stores, Arc::new(catalog), limits, FakeRuntime::default());
        Self { state, controller }
    }

    fn replies(&self) -> Vec<String> {
        let replies = self.controller.runtime.replies.lock();
        let replies = replies.unwrap_or_else(PoisonError::into_inner);
        replies.iter().map(|(message, _)| message.clone()).collect()
    }

    fn locks(&self) -> Vec<Held> {
        let locks = self.controller.runtime.locks.lock();
        locks.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn refuse(&self, scope: LockScope) {
        let refused = self.controller.runtime.refused.lock();
        refused.unwrap_or_else(PoisonError::into_inner).push(scope);
    }

    async fn exec(&self, sql: &str, args: Vec<Value>) {
        self.state
            .exec(sql, args)
            .await
            .expect("run test statement");
    }

    async fn scalar<T: FromSql + Send + 'static>(&self, sql: &'static str, id: &str) -> T {
        let id = id.to_owned();
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, [id], |row| row.get(0))
                    .map_err(|source| SessionError::sql(&source))
            })
            .await
            .expect("read scalar")
    }

    async fn seed(&self, seq: i64, thread_id: &str, preview: &str) -> String {
        let session_id = SessionId::generate().expect("session id").into_inner();
        let metadata = SessionMetadata {
            session_id: session_id.clone(),
            room_id: ROOM.to_owned(),
            user_id: USER.to_owned(),
            thread_id: thread_id.to_owned(),
            seq,
            preview: preview.to_owned(),
            ..SessionMetadata::default()
        };
        let stores = &self.controller.stores;
        stores
            .metadata
            .upsert(&metadata, None)
            .await
            .expect("seed metadata");
        let owner = SessionOwner::new(ROOM, USER);
        stores
            .catalog
            .set_active_session(owner, &session_id, None)
            .await
            .expect("seed catalog");
        session_id
    }

    async fn active(&self) -> Option<String> {
        let owner = SessionOwner::new(ROOM, USER);
        let catalog = &self.controller.stores.catalog;
        catalog
            .get_active_session(owner)
            .await
            .expect("active session")
    }

    async fn begin_deletion(&self, session_id: &str) {
        let session_id = session_id.to_owned();
        self.state
            .db
            .write(WriteOptions::default(), move |tx| {
                usage::begin_session_deletion(tx, &session_id)
            })
            .await
            .expect("begin deletion");
    }

    async fn metadata_rows(&self) -> i64 {
        self.scalar(
            "SELECT count(*) FROM session_metadata WHERE room_id = ?1",
            ROOM,
        )
        .await
    }
}

fn context(thread_id: &str) -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        user_id: USER.to_owned(),
        thread_id: thread_id.to_owned(),
        observed_thread_id: thread_id.to_owned(),
        ..MessageContext::default()
    }
}

fn fail_trigger(name: &str, event: &str) -> String {
    format!("CREATE TRIGGER {name} {event} BEGIN SELECT RAISE(ABORT, 'injected {name}'); END")
}
