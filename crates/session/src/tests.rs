mod catalog;
mod compaction;
mod fakes;
mod ids;
mod metadata;
mod runtime;
mod store;
mod threads;

use std::sync::{Arc, mpsc};
use std::time::Duration;

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params_from_iter;
use sqlitedb::rusqlite::types::Value;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::memoryv2::{AppendParams, ContextError, Repository};
use super::{
    Catalog, MetadataRepo, SessionError, SessionId, SessionMetadata, SessionOwner, ThreadBinding,
};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::{TempState, text};

const ROOM: &str = "room";
const USER: &str = "user";
const OWNER: SessionOwner<'static> = SessionOwner::new(ROOM, USER);
const SEED_BINDING: &str = "INSERT INTO session_thread_bindings (room_id, user_id, thread_id, session_id, created_at) VALUES (?1, ?2, ?3, ?4, 0)";

struct Fixture {
    state: TempState,
    repo: MetadataRepo,
    catalog: Catalog,
}

impl Fixture {
    async fn open() -> Self {
        let state = TempState::open().await;
        let repo = MetadataRepo::new(Arc::clone(&state.db));
        let catalog = Catalog::new(Arc::clone(&state.db), Duration::from_secs(3600));
        Self {
            state,
            repo,
            catalog,
        }
    }

    fn db(&self) -> Arc<StateDb> {
        Arc::clone(&self.state.db)
    }

    async fn exec(&self, statement: &str, args: Vec<Value>) {
        self.state
            .exec(statement, args)
            .await
            .expect("run fixture statement");
    }

    async fn seed_binding(&self, thread_id: &str, session_id: &str) {
        let args = [ROOM, USER, thread_id, session_id].map(text).to_vec();
        self.exec(SEED_BINDING, args).await;
    }

    async fn count(&self, statement: &'static str, args: Vec<Value>) -> i64 {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(statement, params_from_iter(args), |row| row.get(0))
                    .map_err(|source| SessionError::sql(&source))
            })
            .await
            .expect("count rows")
    }

    async fn delete_owned(
        &self,
        owner: SessionOwner<'_>,
        session_id: &str,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<(), SessionError> {
        let [room_id, user_id] = owner.owned();
        let session_id = session_id.to_owned();
        crate::writes::write(&self.state.db, deadline, move |tx| {
            super::delete_owned_session(tx, SessionOwner::new(&room_id, &user_id), &session_id)
        })
        .await
    }

    async fn load(
        &self,
        binding: ThreadBinding,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<(), SessionError> {
        let activation = self.catalog.activation();
        crate::writes::write(&self.state.db, deadline, move |tx| {
            activation.load(tx, &binding)
        })
        .await
    }

    async fn delete_metadata(&self, session_id: &str) {
        self.exec(super::queries::DELETE_METADATA, vec![text(session_id)])
            .await;
    }

    async fn activate(&self, session_id: &str) -> Result<(), SessionError> {
        self.catalog
            .set_active_session(OWNER, session_id, None)
            .await
    }

    async fn active(&self) -> Option<String> {
        self.catalog
            .get_active_session(OWNER)
            .await
            .expect("read active session")
    }

    async fn listed(&self, limit: usize) -> Vec<(String, i64)> {
        let refs = self
            .catalog
            .list_sessions(OWNER, limit)
            .await
            .expect("list sessions");
        refs.into_iter()
            .map(|entry| (entry.session_id, entry.last_activity.unix_seconds()))
            .collect()
    }

    async fn upsert(&self, meta: &SessionMetadata) -> Result<(), SessionError> {
        self.repo.upsert(meta, None).await
    }

    async fn upsert_all(&self, metas: &[SessionMetadata]) {
        for meta in metas {
            assert_eq!(self.upsert(meta).await, Ok(()), "{}", meta.session_id);
        }
    }

    async fn close(self) {
        drop(self.repo);
        drop(self.catalog);
        self.state.close().await;
    }
}

fn metadata(session_id: &str, thread_id: &str, seq: i64) -> SessionMetadata {
    SessionMetadata {
        session_id: session_id.into(),
        room_id: ROOM.into(),
        user_id: USER.into(),
        thread_id: thread_id.into(),
        seq,
        ..SessionMetadata::default()
    }
}

fn binding(thread_id: &str, session_id: &str) -> ThreadBinding {
    ThreadBinding {
        room_id: ROOM.into(),
        user_id: USER.into(),
        thread_id: thread_id.into(),
        session_id: session_id.into(),
    }
}

fn sid() -> String {
    SessionId::generate()
        .expect("generate session id")
        .into_inner()
}

pub async fn append_turn(repo: &Arc<Repository>, params: AppendParams) -> Result<(), ContextError> {
    let writer = Arc::clone(repo);
    repo.db
        .write(WriteOptions::default(), move |tx| {
            writer.append_turn(tx, &params)
        })
        .await
        .map_err(ContextError::from_write)
}

pub struct HeldWriter {
    release: mpsc::Sender<()>,
    done: JoinHandle<()>,
}

impl HeldWriter {
    pub(super) async fn release(self) {
        self.release.send(()).expect("release held writer");
        self.done.await.expect("held writer finished");
    }
}

pub async fn hold_writer(db: &Arc<StateDb>) -> HeldWriter {
    let (release, wait) = mpsc::channel::<()>();
    let (entered, held) = oneshot::channel::<()>();
    let db = Arc::clone(db);
    let done = tokio::spawn(async move {
        db.write(WriteOptions::default(), move |_| {
            entered.send(()).ok();
            wait.recv().ok();
            Ok::<(), SessionError>(())
        })
        .await
        .expect("hold writer");
    });
    held.await.expect("writer held");
    HeldWriter { release, done }
}
