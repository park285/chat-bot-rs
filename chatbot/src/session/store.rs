mod claims;
mod compact;
mod error;
mod pool;
mod pre_generation;
mod settings;
mod stages;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use workercontract::{
    Counters, ExecutorSnapshot, ExecutorTracker, QueueSnapshot, QueueValues, SampleTime,
    WorkerTotals,
};

use super::SessionError;
use super::memoryv2::memtypes::{BudgetPolicy, RequestUsage};
use super::memoryv2::{
    AppendParams, Budget, DEFAULT_RECENT_EMERGENCY_CEILING, MemoryGuard, PatchGenerator,
    PrunePolicy, Repository, render_brief,
};
use super::metadata::{increment_turn_count_once, truncate_preview};
use super::turn_messages::{Session, SessionRevision, Turn};
use crate::ai::{ContextWindowResolver, TokenUsage};
use crate::platform::workerbudget::{WorkerHandle, start_workers};
use crate::storage::statedb::{StateDb, Tx};
use claims::Claims;
use settings::{Parts, first_non_empty};

pub use error::{CloseError, CompactError, StoreError};
pub use pre_generation::PreGeneration;
pub use settings::{CompactionSettings, ConfigError, MemoryOptions};

pub const COMPACTION_JOB_KIND: &str = "memoryv2_compaction";

#[derive(Clone, Copy, Debug)]
pub struct Exchange<'a> {
    pub session_id: &'a str,
    pub room_id: &'a str,
    pub user_id: &'a str,
    pub prompt: &'a str,
    pub answer: &'a str,
    pub usage: TokenUsage,
    pub model: &'a str,
    pub idempotency_key: &'a str,
    pub persona: Option<&'a str>,
}

#[derive(Clone)]
pub struct Store {
    pub(in crate::session) shared: Arc<Shared>,
}

pub(in crate::session) struct CompactionTarget<'a> {
    pub sid: &'a str,
    pub revision: Option<SessionRevision>,
}

pub(in crate::session) struct Shared {
    repo: Repository,
    ttl_seconds: i64,
    default_model: String,
    policy: BudgetPolicy,
    prune: PrunePolicy,
    windows: ContextWindowResolver,
    guard: Arc<dyn MemoryGuard>,
    patcher: Option<PatchGenerator>,
    compaction: CompactionSettings,
    claims: Mutex<Claims>,
    wake: Notify,
    stop: CancellationToken,
    tasks: TaskTracker,
    workers: Arc<Semaphore>,
    cpu: Arc<Semaphore>,
    executor: Arc<ExecutorTracker>,
    totals: Counters,
    running: Mutex<Option<WorkerHandle>>,
}

impl Store {
    pub fn start(
        db: Arc<StateDb>,
        ttl: Duration,
        options: MemoryOptions,
    ) -> Result<Self, ConfigError> {
        Self::build(db, ttl, options, BudgetPolicy::default())
    }

    pub(in crate::session) fn build(
        db: Arc<StateDb>,
        ttl: Duration,
        options: MemoryOptions,
        policy: BudgetPolicy,
    ) -> Result<Self, ConfigError> {
        let parts = options.into_parts()?;
        let shared = Arc::new(Shared::new(db, ttl, parts, policy));
        *shared.running() = Some(start_workers(
            &shared.executor,
            pool::count(shared.compaction.workers),
        ));
        shared.tasks.spawn(pool::dispatch(Arc::clone(&shared)));
        Ok(Self { shared })
    }

    pub async fn load(&self, session_id: &str) -> Result<Session, StoreError> {
        let sid = required(session_id)?;
        let snapshot = self
            .shared
            .repo
            .load(sid)
            .await
            .map_err(StoreError::Storage)?;
        let revision = SessionRevision::from_snapshot(&snapshot);
        let turns = snapshot.recent.into_iter().map(|turn| Turn {
            role: turn.role,
            content: turn.content,
            created_at: turn.created_at,
            persona: turn.persona,
        });
        Ok(Session {
            revision,
            summary: render_brief(&snapshot.state),
            turns: turns.collect(),
        })
    }

    pub async fn append_turn_pair_idempotent(
        &self,
        exchange: &Exchange<'_>,
        deadline: Option<Instant>,
    ) -> Result<(), StoreError> {
        let key = exchange.idempotency_key.trim();
        if key.is_empty() {
            return Err(StoreError::IdempotencyKeyRequired);
        }
        let sid = required(exchange.session_id)?;
        let params = self.shared.append_params(sid, key, exchange);
        self.shared
            .repo
            .append_exchange(params, deadline)
            .await
            .map_err(StoreError::Storage)?;
        self.schedule_compaction(sid);
        Ok(())
    }

    pub(crate) fn schedule_compaction(&self, session_id: &str) {
        self.shared.schedule(session_id);
    }

    pub(crate) fn record_turn(
        &self,
        tx: &Tx<'_>,
        exchange: &Exchange<'_>,
    ) -> Result<(), SessionError> {
        let params = self.shared.turn_params(exchange)?;
        self.shared.apply_turn(tx, &params)
    }

    pub(crate) async fn commit_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
        authorize: impl FnOnce(&Tx<'_>, &str) -> Result<(), SessionError> + Send + 'static,
    ) -> Result<(), SessionError> {
        let params = self.shared.turn_params(exchange)?;
        let shared = Arc::clone(&self.shared);
        let options = sqlitedb::WriteOptions {
            priority: sqlitedb::Priority::High,
            deadline: Some(deadline),
        };
        self.shared
            .repo
            .db
            .write(options, move |tx| {
                authorize(tx, &params.idempotency_key)?;
                shared.apply_turn(tx, &params)
            })
            .await
            .map_err(SessionError::from_write)?;
        self.schedule_compaction(exchange.session_id.trim());
        Ok(())
    }

    pub async fn remove_applied_exchange(
        &self,
        session_id: &str,
        idempotency_key: &str,
        deadline: Option<Instant>,
    ) -> Result<(), StoreError> {
        let sid = required(session_id)?;
        self.shared
            .repo
            .remove_applied_exchange(sid, idempotency_key, deadline)
            .await
            .map_err(StoreError::Storage)
    }

    pub fn input_admission_limit(&self, model: &str) -> i64 {
        self.shared
            .budget()
            .input_admission_limit(self.shared.model(model))
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        pool::close(&self.shared, deadline).await
    }

    pub fn executor_snapshot(&self) -> ExecutorSnapshot {
        self.shared.executor.snapshot(std::time::Instant::now())
    }

    pub fn queue_snapshot(&self) -> QueueSnapshot {
        let (depth, oldest_queued_age) = self.shared.claims().queue_values(Instant::now());
        let values = QueueValues {
            depth: pool::count(depth),
            oldest_queued_age,
        };
        QueueSnapshot::current(values, SampleTime::now())
    }

    pub fn totals(&self) -> WorkerTotals {
        self.shared.totals.snapshot()
    }
}

impl Shared {
    fn new(db: Arc<StateDb>, ttl: Duration, parts: Parts, policy: BudgetPolicy) -> Self {
        let workers = parts.compaction.workers;
        Self {
            repo: Repository::new(db, DEFAULT_RECENT_EMERGENCY_CEILING),
            ttl_seconds: i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX),
            default_model: parts.default_model,
            policy,
            prune: PrunePolicy::default(),
            windows: parts.windows,
            guard: parts.guard,
            patcher: parts.patcher,
            compaction: parts.compaction,
            claims: Mutex::default(),
            wake: Notify::new(),
            stop: CancellationToken::new(),
            tasks: TaskTracker::new(),
            workers: Arc::new(Semaphore::new(workers)),
            cpu: Arc::new(Semaphore::new(workers)),
            executor: Arc::new(ExecutorTracker::default()),
            totals: Counters::default(),
            running: Mutex::default(),
        }
    }

    fn claims(&self) -> MutexGuard<'_, Claims> {
        self.claims.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn running(&self) -> MutexGuard<'_, Option<WorkerHandle>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    const fn budget(&self) -> Budget<'_> {
        Budget {
            policy: &self.policy,
            windows: &self.windows,
        }
    }

    fn model<'a>(&'a self, model: &'a str) -> &'a str {
        first_non_empty(model, &self.default_model)
    }

    fn turn_params(&self, exchange: &Exchange<'_>) -> Result<AppendParams, SessionError> {
        let key = exchange.idempotency_key.trim();
        let session = exchange.session_id.trim();
        if key.is_empty() || session.is_empty() {
            return Err(SessionError::IdentityRequired);
        }
        Ok(self.append_params(session, key, exchange))
    }

    fn apply_turn(&self, tx: &Tx<'_>, params: &AppendParams) -> Result<(), SessionError> {
        self.repo.append_turn(tx, params)?;
        let preview = truncate_preview(&params.prompt);
        let result = increment_turn_count_once(tx, &params.sid, &params.idempotency_key, &preview)?;
        if !result.session_found {
            return Err(SessionError::MetadataNotFound);
        }
        Ok(())
    }

    fn append_params(&self, sid: &str, key: &str, exchange: &Exchange<'_>) -> AppendParams {
        let usage = exchange.usage;
        AppendParams {
            sid: sid.to_owned(),
            room_id: exchange.room_id.to_owned(),
            user_id: exchange.user_id.to_owned(),
            idempotency_key: key.to_owned(),
            prompt: exchange.prompt.to_owned(),
            answer: exchange.answer.to_owned(),
            usage: RequestUsage {
                input_tokens: usage.input,
                output_tokens: usage.output,
                total_tokens: usage.total,
                cached_input: usage.cached_input,
                reasoning_output: usage.reasoning_output,
            },
            model: self.model(exchange.model).to_owned(),
            ttl_seconds: self.ttl_seconds,
            persona: exchange
                .persona
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
        }
    }

    #[cfg(test)]
    pub(in crate::session) fn claimed(&self, sid: &str) -> (bool, bool) {
        self.claims().claimed(sid)
    }

    #[cfg(test)]
    pub(in crate::session) fn committing(&self, sid: &str) -> bool {
        self.claims().committing(sid)
    }

    #[cfg(test)]
    pub(in crate::session) fn occupy(&self, sid: &str) -> Result<bool, StoreError> {
        self.claims().start(sid)
    }
}

fn required(session_id: &str) -> Result<&str, StoreError> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Err(StoreError::SessionIdRequired);
    }
    Ok(sid)
}
