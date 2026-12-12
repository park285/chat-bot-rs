mod trace;

use std::collections::{BTreeMap, HashSet};
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlitedb::WriteOptions;
use tokio::time::Instant;

use super::pipeline::ask;
use super::support::{
    CHAT_MODEL, Checkpoint, FakeGenerator, Park, QUESTION, context, locked, parts, settings,
    stored_reply,
};
use crate::ai::ContextWindowResolver;
use crate::bot::answer::{Controller, Memory, Outgoing, Runtime, SessionMemory, Staging};
use crate::bot::irisreply::DeliveryOutcome;
use crate::bot::types::{MessageContext, PolicyReplier, ReplyPolicy};
use crate::bot::usage::{self, ReplyState, StoredReply};
use crate::platform::observability::Metrics;
use crate::platform::promptguard::{CheckError, Config, Guard};
use crate::session::{
    CompactionSettings, Exchange, MemoryOptions, MetadataRepo, PreGeneration, Session,
    SessionError, SessionId, Store, StoreError, TurnApplication, TurnCountApplyResult,
};
use crate::tests::support::{TempState, text};

const SEED_SESSION: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at) VALUES (?1,?2,?3,1,0,0)";

struct StoredRuntime {
    repo: usage::Repository,
    park: Park,
    delivered: Mutex<HashSet<String>>,
    failures: Mutex<Vec<String>>,
}

impl PolicyReplier for StoredRuntime {
    fn send_reply_with_policy(
        &self,
        _context: &MessageContext,
        _message: &str,
        _policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        ready(true)
    }
}

impl Runtime for StoredRuntime {
    type OutboxError = usage::Error;

    async fn load_reply(
        &self,
        context: &MessageContext,
    ) -> Result<Option<StoredReply>, usage::Error> {
        self.repo.load_reply(&context.canonical_message_id).await
    }

    async fn stage_reply(
        &self,
        context: &MessageContext,
        staging: Staging,
    ) -> Result<StoredReply, usage::Error> {
        self.park.check(Checkpoint::Stage).await;
        let reply = stored_reply(context, staging).reply;
        self.repo.stage_reply(reply, WriteOptions::default()).await
    }

    async fn mark_reply_delivered(&self, context: &MessageContext) -> bool {
        self.park.check(Checkpoint::Mark).await;
        self.repo
            .mark_reply_delivered(&context.canonical_message_id, WriteOptions::default())
            .await
            .is_ok()
    }

    async fn clear_reply(&self, context: &MessageContext) -> bool {
        self.park.check(Checkpoint::Clear).await;
        self.repo
            .clear_reply(&context.canonical_message_id, WriteOptions::default())
            .await
            .is_ok()
    }

    async fn send_answer(
        &self,
        _context: &MessageContext,
        outgoing: Outgoing<'_>,
    ) -> Option<DeliveryOutcome> {
        let id = outgoing.reply.reply.client_request_id.clone();
        let fresh = locked(&self.delivered).insert(id);
        self.park.check(Checkpoint::Send).await;
        Some(if fresh {
            DeliveryOutcome::Fresh
        } else {
            DeliveryOutcome::Duplicate
        })
    }

    fn outbox_failure(
        &self,
        _context: &MessageContext,
        error: &usage::Error,
    ) -> impl Future<Output = ()> + Send {
        locked(&self.failures).push(error.to_string());
        ready(())
    }

    fn report_usage_failure(&self, _context: &MessageContext) -> impl Future<Output = ()> + Send {
        ready(())
    }

    fn report_delivery_conflict(
        &self,
        _context: &MessageContext,
    ) -> impl Future<Output = ()> + Send {
        ready(())
    }

    fn mention_answer(
        &self,
        _context: &MessageContext,
        answer: String,
    ) -> impl Future<Output = String> + Send {
        ready(answer)
    }

    fn send_mention(&self, _context: &MessageContext) -> impl Future<Output = ()> + Send {
        ready(())
    }

    fn guard_failure(
        &self,
        _context: &MessageContext,
        _error: &CheckError,
    ) -> impl Future<Output = ()> + Send {
        ready(())
    }
}

struct ParkedMemory {
    inner: SessionMemory,
    park: Arc<Park>,
}

impl Memory for ParkedMemory {
    async fn load(&self, session_id: &str) -> Result<Session, StoreError> {
        self.inner.load(session_id).await
    }

    async fn append(&self, exchange: &Exchange<'_>, deadline: Instant) -> Result<(), StoreError> {
        self.park.check(Checkpoint::Append).await;
        self.inner.append(exchange, deadline).await
    }

    async fn remove_applied(
        &self,
        session_id: &str,
        key: &str,
        deadline: Instant,
    ) -> Result<(), StoreError> {
        self.park.check(Checkpoint::Cleanup).await;
        self.inner.remove_applied(session_id, key, deadline).await
    }

    async fn compact(&self, request: PreGeneration<'_>) -> Result<bool, StoreError> {
        self.inner.compact(request).await
    }

    fn admission_limit(&self, model: &str) -> i64 {
        self.inner.admission_limit(model)
    }

    async fn count_turn(
        &self,
        application: TurnApplication<'_>,
        deadline: Instant,
    ) -> Result<TurnCountApplyResult, SessionError> {
        self.park.check(Checkpoint::Count).await;
        self.inner.count_turn(application, deadline).await
    }
}

struct Stack {
    state: TempState,
    controller: Controller<StoredRuntime, Arc<ParkedMemory>>,
    memory: Arc<ParkedMemory>,
    generator: Arc<FakeGenerator>,
    memory_park: Arc<Park>,
    metadata: Arc<MetadataRepo>,
    context: MessageContext,
}

fn memory_options() -> MemoryOptions {
    let guard = Guard::new(Config::default()).expect("disabled guard");
    MemoryOptions {
        generator: None,
        patch_model: String::new(),
        default_model: CHAT_MODEL.to_owned(),
        patch_timeout: Duration::from_secs(5),
        guard: Arc::new(guard),
        context_windows: ContextWindowResolver::new(&BTreeMap::new(), Some(1_000_000)),
        compaction: CompactionSettings {
            workers: 1,
            queue_size: 4,
            job_timeout: Duration::from_secs(10),
            max_queue_age: Duration::from_mins(1),
        },
    }
}

impl Stack {
    async fn open() -> Self {
        let state = TempState::open().await;
        let db = Arc::clone(&state.db);
        let mut context = context();
        context.active_session_id = SessionId::generate().expect("session id").into_inner();
        let row = [
            &context.active_session_id,
            &context.room_id,
            &context.user_id,
        ]
        .map(|value| text(value));
        state
            .exec(SEED_SESSION, row.to_vec())
            .await
            .expect("seed session");
        let store = Store::start(Arc::clone(&db), Duration::from_hours(1), memory_options())
            .expect("store");
        let metadata = Arc::new(MetadataRepo::new(Arc::clone(&db)));
        let memory_park = Arc::new(Park::default());
        let memory = Arc::new(ParkedMemory {
            inner: SessionMemory {
                store,
                metadata: Arc::clone(&metadata),
            },
            park: Arc::clone(&memory_park),
        });
        let runtime = StoredRuntime {
            repo: usage::Repository::new(db),
            park: Park::default(),
            delivered: Mutex::new(HashSet::new()),
            failures: Mutex::new(Vec::new()),
        };
        let generator = Arc::new(FakeGenerator::default());
        let metrics = Arc::new(Metrics::default());
        let controller = Controller::new(
            parts(&generator, Arc::clone(&memory), &metrics),
            settings(),
            runtime,
        )
        .expect("controller");
        Self {
            state,
            controller,
            memory,
            generator,
            memory_park,
            metadata,
            context,
        }
    }

    fn park(&self, checkpoint: Checkpoint) -> &Park {
        match checkpoint {
            Checkpoint::Append | Checkpoint::Count | Checkpoint::Cleanup => &self.memory_park,
            Checkpoint::Stage | Checkpoint::Send | Checkpoint::Mark | Checkpoint::Clear => {
                &self.controller.runtime().park
            }
        }
    }

    async fn interrupt_and_retry(&self, checkpoint: Checkpoint) {
        let park = self.park(checkpoint);
        *locked(&park.at) = Some(checkpoint);
        tokio::select! {
            () = self.controller.ask(ask(&self.context, QUESTION)) => panic!("finished past {checkpoint:?}"),
            () = park.reached.notified() => {}
        }
        *locked(&park.at) = None;
        self.controller.ask(ask(&self.context, QUESTION)).await;
    }
}

#[tokio::test]
async fn real_storage_survives_cancellation_at_every_checkpoint() {
    for checkpoint in [
        Checkpoint::Stage,
        Checkpoint::Send,
        Checkpoint::Mark,
        Checkpoint::Append,
        Checkpoint::Count,
        Checkpoint::Clear,
        Checkpoint::Cleanup,
    ] {
        let stack = Stack::open().await;
        stack.interrupt_and_retry(checkpoint).await;
        stack.verify(checkpoint).await;
        stack.state.close().await;
    }
}

impl Stack {
    async fn verify(&self, checkpoint: Checkpoint) {
        self.verify_outbox(checkpoint).await;
        self.verify_session(checkpoint).await;
    }

    async fn verify_outbox(&self, checkpoint: Checkpoint) {
        let stack = self;
        let runtime = stack.controller.runtime();
        let stored = runtime
            .repo
            .load_reply(&stack.context.canonical_message_id)
            .await
            .expect("load reply");
        assert_eq!(
            stored.map(|stored| stored.state),
            Some(ReplyState::Finalized),
            "{checkpoint:?}"
        );
        assert_eq!(locked(&runtime.delivered).len(), 1, "{checkpoint:?}");
        assert_eq!(
            *locked(&runtime.failures),
            Vec::<String>::new(),
            "{checkpoint:?}"
        );
        let generations = if checkpoint == Checkpoint::Stage {
            2
        } else {
            1
        };
        assert_eq!(
            stack.generator.requests().len(),
            generations,
            "{checkpoint:?}"
        );
    }

    async fn verify_session(&self, checkpoint: Checkpoint) {
        let stack = self;
        let session = stack
            .memory
            .load(&stack.context.active_session_id)
            .await
            .expect("load session");
        assert_eq!(session.turns.len(), 2, "{checkpoint:?}");
        let metadata = stack
            .metadata
            .get_by_session_ids(std::slice::from_ref(&stack.context.active_session_id))
            .await
            .expect("metadata");
        assert_eq!(metadata[0].turn_count, 1, "{checkpoint:?}");
    }
}
