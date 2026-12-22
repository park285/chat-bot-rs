use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_guard::promptguard::{Decision, Source};
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, ContextWindowResolver, Generation, GenerationError,
    Generator, TokenUsage,
};
use sqlitedb::rusqlite::types::Value;
use tokio::sync::{Semaphore, mpsc};
use tokio::time::{Instant, timeout};

use super::super::memoryv2::memtypes::{BudgetPolicy, RequestUsage, Snapshot};
use super::super::memoryv2::{
    AppendParams, DEFAULT_RECENT_EMERGENCY_CEILING, GuardUnavailable, MemoryGuard, Repository,
};
use super::super::{CompactionSettings, Exchange, MemoryOptions, SessionError, Store};
use super::{ROOM, USER, append_turn};
use chatbot_state::testsupport::{TempState, text};

pub(super) const MODEL: &str = "unknown-model";
pub(super) const NOOP_PATCH: &str =
    r#"{"patch_schema_version":1,"merge_version":1,"segment_summary":"noop"}"#;
const SEED_OWNER: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,seq,created_at,updated_at) SELECT ?1,?2,?3,coalesce(max(seq),0)+1,0,0 FROM session_metadata WHERE room_id=?2 AND user_id=?3 ON CONFLICT(session_id) DO NOTHING";
const SEVEN_HUNDRED_TOKENS: usize = 2098;
const WAIT: Duration = Duration::from_secs(5);

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn padded(content: &str) -> String {
    let pad = SEVEN_HUNDRED_TOKENS.saturating_sub(content.chars().count());
    format!("{content}{}", ".".repeat(pad))
}

#[derive(Clone, Debug)]
pub(super) struct Seen {
    pub(super) request: CompletionRequest,
    pub(super) deadline: Instant,
    pub(super) operation: Option<String>,
}

#[derive(Debug)]
struct ProviderFailure;

impl fmt::Display for ProviderFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("provider failure")
    }
}

impl std::error::Error for ProviderFailure {}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Script {
    pub(super) blocked: usize,
    pub(super) failing: usize,
    pub(super) panicking: usize,
}

pub(super) struct FakeGenerator {
    text: Mutex<String>,
    script: Mutex<Script>,
    calls: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    gate: Semaphore,
    started: mpsc::UnboundedSender<usize>,
    observed: tokio::sync::Mutex<mpsc::UnboundedReceiver<usize>>,
    seen: Mutex<Vec<Seen>>,
}

impl FakeGenerator {
    fn new() -> Self {
        let (started, observed) = mpsc::unbounded_channel();
        Self {
            text: Mutex::new(NOOP_PATCH.to_owned()),
            script: Mutex::default(),
            calls: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            gate: Semaphore::new(0),
            started,
            observed: tokio::sync::Mutex::new(observed),
            seen: Mutex::default(),
        }
    }

    pub(super) fn reply(&self, text: &str) {
        text.clone_into(&mut lock(&self.text));
    }

    pub(super) fn script(&self, script: Script) {
        *lock(&self.script) = script;
    }

    pub(super) fn release(&self, permits: usize) {
        self.gate.add_permits(permits);
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    pub(super) fn seen(&self) -> Vec<Seen> {
        lock(&self.seen).clone()
    }

    pub(super) async fn started(&self, want: usize) {
        let call = timeout(WAIT, self.observed.lock().await.recv())
            .await
            .expect("generator call started in time")
            .expect("generator still observed");
        assert_eq!(call, want);
    }

    async fn respond(&self, call: usize) -> Result<CompletionResult, GenerationError> {
        let script = *lock(&self.script);
        if call <= script.blocked {
            self.gate.acquire().await.expect("gate open").forget();
        }
        assert!(call > script.panicking, "scripted generator panic");
        if call <= script.failing {
            return Err(GenerationError::new(
                CompletionResult::default(),
                ProviderFailure,
            ));
        }
        Ok(CompletionResult {
            text: lock(&self.text).clone(),
            ..CompletionResult::default()
        })
    }
}

struct Active<'a>(&'a AtomicUsize);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Generator for FakeGenerator {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            let _active = Active(&self.active);
            self.peak.fetch_max(active, Ordering::SeqCst);
            lock(&self.seen).push(Seen {
                request: request.clone(),
                deadline,
                operation: operation.map(str::to_owned),
            });
            self.started.send(call).ok();
            self.respond(call).await
        })
    }
}

type Check = (String, Source);

#[derive(Default)]
pub(super) struct TestGuard {
    blocked: String,
    unavailable: bool,
    checks: Mutex<Vec<Check>>,
    held: Mutex<bool>,
    released: Condvar,
}

impl TestGuard {
    pub(super) fn held() -> Self {
        Self {
            held: Mutex::new(true),
            ..Self::default()
        }
    }

    pub(super) fn release(&self) {
        *lock(&self.held) = false;
        self.released.notify_all();
    }

    pub(super) fn blocking(sentinel: &str) -> Self {
        Self {
            blocked: sentinel.to_owned(),
            ..Self::default()
        }
    }

    pub(super) fn unavailable() -> Self {
        Self {
            unavailable: true,
            ..Self::default()
        }
    }

    pub(super) fn checks(&self) -> Vec<Check> {
        lock(&self.checks).clone()
    }
}

impl MemoryGuard for TestGuard {
    fn check(&self, text: &str, source: Source) -> Result<Decision, GuardUnavailable> {
        lock(&self.checks).push((text.to_owned(), source));
        let mut held = lock(&self.held);
        while *held {
            held = self
                .released
                .wait(held)
                .unwrap_or_else(PoisonError::into_inner);
        }
        drop(held);
        if self.unavailable {
            return Err(GuardUnavailable);
        }
        if !self.blocked.is_empty() && text.contains(&self.blocked) {
            return Ok(Decision::Review);
        }
        Ok(Decision::Allow)
    }
}

pub(super) struct Setup {
    pub(super) policy: BudgetPolicy,
    pub(super) generator: bool,
    pub(super) guard: TestGuard,
    pub(super) windows: ContextWindowResolver,
    pub(super) compaction: CompactionSettings,
    pub(super) default_model: &'static str,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            policy: BudgetPolicy::default(),
            generator: true,
            guard: TestGuard::default(),
            windows: windows(&[], Some(32_000)),
            compaction: CompactionSettings {
                workers: 1,
                queue_size: 8,
                job_timeout: WAIT,
                max_queue_age: WAIT,
            },
            default_model: MODEL,
        }
    }
}

impl Setup {
    pub(super) fn compacting() -> Self {
        let mut setup = Self::default();
        setup.policy.target_tail_exchanges = 1;
        setup.policy.target_tail_tokens = 1000;
        setup
    }
}

pub(super) fn windows(models: &[(&str, u64)], fallback: Option<u64>) -> ContextWindowResolver {
    let overrides: BTreeMap<String, u64> = models
        .iter()
        .map(|(model, window)| ((*model).to_owned(), *window))
        .collect();
    ContextWindowResolver::new(&overrides, fallback)
}

pub(super) struct Seed<'a> {
    pub(super) sid: &'a str,
    pub(super) prompt: &'a str,
    pub(super) answer: &'a str,
    pub(super) input_tokens: i64,
}

pub(super) struct StoreFixture {
    pub(super) state: TempState,
    pub(super) store: Store,
    pub(super) generator: Arc<FakeGenerator>,
    pub(super) guard: Arc<TestGuard>,
    repo: Arc<Repository>,
}

impl StoreFixture {
    pub(super) async fn open(setup: Setup) -> Self {
        let state = TempState::open().await;
        let generator = Arc::new(FakeGenerator::new());
        let guard = Arc::new(setup.guard);
        let patch_client: Arc<dyn Generator> = generator.clone();
        let options = MemoryOptions {
            generator: setup.generator.then_some(patch_client),
            patch_model: String::new(),
            default_model: setup.default_model.to_owned(),
            patch_timeout: WAIT,
            guard: guard.clone(),
            context_windows: setup.windows,
            compaction: setup.compaction,
        };
        let ttl = Duration::from_mins(1);
        let store = Store::build(Arc::clone(&state.db), ttl, options, setup.policy)
            .expect("start session store");
        let repo = Arc::new(Repository::new(
            Arc::clone(&state.db),
            DEFAULT_RECENT_EMERGENCY_CEILING,
        ));
        Self {
            state,
            store,
            generator,
            guard,
            repo,
        }
    }

    pub(super) async fn exec(&self, statement: &str, args: Vec<Value>) {
        self.state
            .exec(statement, args)
            .await
            .expect("run fixture statement");
    }

    pub(super) async fn seed_owner(&self, sid: &str) {
        self.exec(SEED_OWNER, [sid, ROOM, USER].map(text).to_vec())
            .await;
    }

    pub(super) async fn seed(&self, sid: &str, input_tokens: i64) {
        let seed = Seed {
            sid,
            prompt: "질문",
            answer: "답변",
            input_tokens,
        };
        self.seed_with(&seed).await;
    }

    pub(super) async fn seed_with(&self, seed: &Seed<'_>) {
        self.seed_owner(seed.sid).await;
        let params = AppendParams {
            sid: seed.sid.to_owned(),
            room_id: ROOM.to_owned(),
            user_id: USER.to_owned(),
            prompt: padded(seed.prompt),
            answer: padded(seed.answer),
            usage: RequestUsage {
                input_tokens: seed.input_tokens,
                output_tokens: 300,
                ..RequestUsage::default()
            },
            model: MODEL.to_owned(),
            ttl_seconds: 60,
            ..AppendParams::default()
        };
        assert_eq!(append_turn(&self.repo, params).await, Ok(()));
    }

    pub(super) async fn seed_small(&self, sid: &str, model: &str) {
        let params = AppendParams {
            sid: sid.to_owned(),
            room_id: ROOM.to_owned(),
            user_id: USER.to_owned(),
            prompt: "a".to_owned(),
            answer: "b".to_owned(),
            model: model.to_owned(),
            ttl_seconds: 60,
            ..AppendParams::default()
        };
        assert_eq!(append_turn(&self.repo, params).await, Ok(()));
    }

    pub(super) async fn snapshot(&self, sid: &str) -> Snapshot {
        self.repo.load(sid).await.expect("load snapshot")
    }

    pub(super) async fn append(&self, sid: &str, prompt: &str) -> Result<(), SessionError> {
        self.append_pair(sid, [prompt, "답변"]).await
    }

    pub(super) async fn append_pair(&self, sid: &str, pair: [&str; 2]) -> Result<(), SessionError> {
        let [prompt, answer] = pair;
        let key = format!("compaction:{sid}:{prompt}");
        let exchange = Exchange {
            session_id: sid,
            room_id: ROOM,
            user_id: USER,
            prompt,
            answer,
            usage: TokenUsage {
                input: 13_000,
                output: 300,
                ..TokenUsage::default()
            },
            model: MODEL,
            idempotency_key: &key,
            persona: None,
        };
        self.store
            .commit_turn(&exchange, Self::deadline(), |_, _| Ok(()))
            .await
    }

    pub(super) async fn idle(&self, sid: &str) {
        let deadline = Instant::now() + WAIT;
        while self.store.shared.claimed(sid) != (false, false) {
            assert!(Instant::now() < deadline, "compaction claim stayed held");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub(super) fn deadline() -> Instant {
        Instant::now() + WAIT
    }

    pub(super) async fn close(self) {
        let closed = self.store.close(Instant::now() + WAIT).await;
        assert_eq!(closed, Ok(()));
        self.state.close().await;
    }
}
