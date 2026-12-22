mod trace;

use std::collections::{BTreeMap, HashSet};
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chatbot_features::irisreply::{Confirmed, Delivery, Unconfirmed};
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_guard::promptguard::{CheckError, Guard};
use chatbot_observability::Metrics;
use chatbot_provider::ai::ContextWindowResolver;
use chatbot_quota::usage::{self, QuestionSettlement, ReplyState, SettlementOptions, StoredReply};
use chatbot_session::{
    CompactionSettings, Exchange, MemoryOptions, MetadataRepo, PreGeneration, Session,
    SessionError, SessionId, Store, StoreError,
};
use chatbot_state::storage::webhook_inbox::EffectClaim;
use chatbot_state::testsupport::{TempState, guard_config, text};
use sqlitedb::WriteOptions;
use tokio::time::Instant;

use super::pipeline::ask;
use super::support::{
    CHAT_MODEL, Checkpoint, FakeGenerator, Park, QUESTION, context, locked, parts, settings,
    stored_reply,
};
use crate::answer::{Controller, Memory, Outgoing, Runtime, Staging};

const SEED_SESSION: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at) VALUES (?1,?2,?3,1,0,0)";

struct StoredRuntime {
    repo: usage::Repository,
    park: Park,
    delivered: Mutex<HashSet<String>>,
    failures: Mutex<Vec<String>>,
}

impl StoredRuntime {
    async fn settle(&self, context: &MessageContext, settlement: QuestionSettlement) -> bool {
        let options = SettlementOptions {
            claim: None,
            write: WriteOptions::default(),
        };
        self.repo
            .transition(&context.canonical_message_id, settlement, options)
            .await
            .is_ok()
    }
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

    fn begin_generation(
        &self,
        _context: &MessageContext,
        _deadline: Instant,
    ) -> impl Future<Output = bool> + Send {
        ready(true)
    }

    fn begin_delivery(&self, _context: &MessageContext) -> impl Future<Output = bool> + Send {
        ready(true)
    }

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
        self.settle(context, QuestionSettlement::Delivered).await
    }

    async fn clear_reply(&self, context: &MessageContext) -> bool {
        self.park.check(Checkpoint::Clear).await;
        self.settle(context, QuestionSettlement::Cleared).await
    }

    async fn send_answer(&self, _context: &MessageContext, outgoing: Outgoing<'_>) -> Delivery {
        let id = outgoing.reply.reply.client_request_id.clone();
        let fresh = locked(&self.delivered).insert(id);
        self.park.check(Checkpoint::Send).await;
        Ok(if fresh {
            Confirmed::Fresh
        } else {
            Confirmed::Duplicate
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

    fn report_unconfirmed(
        &self,
        _context: &MessageContext,
        _failure: Unconfirmed,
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
}

struct ParkedMemory {
    inner: Store,
    park: Arc<Park>,
}

impl Memory for Arc<ParkedMemory> {
    async fn load(&self, session_id: &str) -> Result<Session, StoreError> {
        self.inner.load(session_id).await
    }

    async fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
        claim: Option<Arc<EffectClaim>>,
    ) -> Result<(), SessionError> {
        self.park.check(Checkpoint::BeforeTurn).await;
        self.inner.apply_turn(exchange, deadline, claim).await?;
        self.park.check(Checkpoint::AfterTurn).await;
        Ok(())
    }

    async fn compact(&self, request: PreGeneration<'_>) -> Result<bool, StoreError> {
        self.inner.compact(request).await
    }

    fn admission_limit(&self, model: &str) -> i64 {
        self.inner.admission_limit(model)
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
    let guard = Guard::new(guard_config()).expect("disabled guard");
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
        Self::configured(memory_options(), FakeGenerator::default()).await
    }

    async fn configured(options: MemoryOptions, generator: FakeGenerator) -> Self {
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
        let store = Store::start(Arc::clone(&db), Duration::from_hours(1), options).expect("store");
        let metadata = Arc::new(MetadataRepo::new(Arc::clone(&db)));
        let memory_park = Arc::new(Park::default());
        let memory = Arc::new(ParkedMemory {
            inner: store,
            park: Arc::clone(&memory_park),
        });
        let runtime = StoredRuntime {
            repo: usage::Repository::new(db),
            park: Park::default(),
            delivered: Mutex::new(HashSet::new()),
            failures: Mutex::new(Vec::new()),
        };
        let generator = Arc::new(generator);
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
            Checkpoint::BeforeTurn | Checkpoint::AfterTurn => &self.memory_park,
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
        Checkpoint::BeforeTurn,
        Checkpoint::AfterTurn,
        Checkpoint::Clear,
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

impl chatbot_features::types::GuardReporter for StoredRuntime {
    fn guard_failure(
        &self,
        _context: &MessageContext,
        _error: &CheckError,
    ) -> impl Future<Output = ()> + Send {
        ready(())
    }
}

async fn concurrent_append(stack: &Stack) {
    let context = &stack.context;
    let exchange = Exchange {
        session_id: &context.active_session_id,
        room_id: &context.room_id,
        user_id: &context.user_id,
        prompt: "먼저 도착한 질문",
        answer: "먼저 반영한 답변",
        model: CHAT_MODEL,
        usage: chatbot_provider::ai::TokenUsage::default(),
        idempotency_key: "concurrent",
        persona: None,
    };
    stack
        .memory
        .inner
        .commit_turn(
            &exchange,
            Instant::now() + Duration::from_secs(5),
            |_, _| Ok(()),
        )
        .await
        .expect("append");
}

#[tokio::test]
async fn a_real_append_during_counting_forces_recomposition_before_staging_usage() {
    use tokio::sync::Notify;
    let options = MemoryOptions {
        generator: Some(Arc::new(FakeGenerator::default())),
        ..memory_options()
    };
    let generator = FakeGenerator {
        first_count: Some((Notify::new(), Notify::new())),
        ..FakeGenerator::default()
    }
    .counting(vec![Ok(400_000), Ok(345)]);
    let stack = Stack::configured(options, generator).await;
    append_during_preflight(&stack).await;
    let counted = stack.generator.counted();
    assert_eq!(counted.len(), 2);
    let seen = |index: usize| {
        counted[index]
            .messages
            .iter()
            .any(|m| m.content.contains("먼저 반영한 답변"))
    };
    assert!(!seen(0));
    assert!(seen(1));
    assert_eq!(stack.generator.requests(), [counted[1].clone()]);
    let reply = stack
        .controller
        .runtime()
        .repo
        .load_reply(&stack.context.canonical_message_id)
        .await
        .expect("load")
        .expect("answer");
    assert_eq!(reply.state, ReplyState::Finalized);
    assert_eq!(
        reply.reply.content.answer().expect("tokens").tokens.input,
        345
    );
    stack
        .memory
        .inner
        .close(Instant::now() + Duration::from_secs(5))
        .await
        .expect("drain");
    stack.state.close().await;
}

async fn append_during_preflight(stack: &Stack) {
    let (reached, release) = stack.generator.first_count.as_ref().expect("barrier");
    let mut request = Box::pin(stack.controller.ask(ask(&stack.context, QUESTION)));
    tokio::select! {
        () = &mut request => panic!("no preflight"),
        () = reached.notified() => {}
    }
    concurrent_append(stack).await;
    release.notify_one();
    request.await;
}
