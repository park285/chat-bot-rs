use std::collections::{HashSet, VecDeque};
use std::future::{Future, ready};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_features::irisreply::{Confirmed, Delivery, DeliveryOutcome, Unconfirmed};
use chatbot_features::promptcomposer::Composer;
use chatbot_features::response::{LabelCatalog, Renderer};
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_guard::promptguard::CheckError;
use chatbot_observability::{Metrics, Moment, Scrape};
use chatbot_provider::ai::{
    BoxError, CompletionRequest, CompletionResult, Counting, Estimating, Generation,
    GenerationError, Generator, InputTokenCounter, VideoEstimator,
};
use chatbot_quota::usage::{Reply, ReplyState, StoredReply};
use chatbot_session::messages::Catalog;
use chatbot_session::prompt::Store;
use chatbot_session::{Exchange, PreGeneration, Session, SessionError, StoreError};
use chatbot_state::storage::webhook_inbox::EffectClaim;
use chatbot_state::testsupport::guard;
use iris_client::webhook::SignatureVersionDiagnostics;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::answer::{Controller, Memory, Outgoing, Parts, Runtime, Settings, Staging};

pub const PROMPTS: &str = include_str!("../../../../../configs/prompts.ko.yml");
pub const PERSONAS: &str = include_str!("../../../../../configs/personas.yml");
pub const MESSAGES: &str = include_str!("../../../../../configs/messages.ko.yml");
pub const LABELS: &str = include_str!("../../../../../configs/ui_labels.yml");
pub const RENDERER: &str = include_str!("../../../../../configs/response_renderer.yml");
pub const SCHEMA: &str = include_str!("../../../../../configs/schemas/bot.json");

pub const CHAT_MODEL: &str = "chat-model";
pub const IMAGE_MODEL: &str = "vision-model";
pub const QUESTION: &str = "오늘 서울 날씨 알려줘";

pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn structured(body: &str) -> String {
    json!({"response_mode": "answer", "answer_body": body}).to_string()
}

pub fn answer(body: &str) -> CompletionResult {
    CompletionResult {
        text: structured(body),
        model: "provider-model".to_owned(),
        ..CompletionResult::default()
    }
}

pub fn context() -> MessageContext {
    MessageContext {
        room_id: "room-1".to_owned(),
        user_id: "42".to_owned(),
        sender_name: "tester".to_owned(),
        canonical_message_id: "message:1".to_owned(),
        active_session_id: "session-1".to_owned(),
        ..MessageContext::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Checkpoint {
    Stage,
    Send,
    Mark,
    BeforeTurn,
    AfterTurn,
    Clear,
}

#[derive(Default)]
pub struct Park {
    pub at: Mutex<Option<Checkpoint>>,
    pub reached: Notify,
}

impl Park {
    pub async fn check(&self, checkpoint: Checkpoint) {
        let parked = *locked(&self.at) == Some(checkpoint);
        if parked {
            self.reached.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Default)]
pub struct RuntimeState {
    pub stored: Option<StoredReply>,
    pub events: Vec<&'static str>,
    pub replies: Vec<String>,
    pub sent: Vec<(StoredReply, bool)>,
    pub guard_failures: Vec<CheckError>,
    pub deliveries: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    Load,
    Stage,
    Mark,
    Clear,
    Reply,
    HangProgress,
    SessionLoad,
    Append,
    Count,
    SessionMissing,
    Compact,
}

pub struct RuntimeScript {
    pub send: Option<DeliveryOutcome>,
    pub faults: HashSet<Fault>,
}

impl Default for RuntimeScript {
    fn default() -> Self {
        Self {
            send: Some(DeliveryOutcome::Fresh),
            faults: HashSet::new(),
        }
    }
}

#[derive(Default)]
pub struct FakeRuntime {
    pub state: Mutex<RuntimeState>,
    pub script: Mutex<RuntimeScript>,
    pub park: Arc<Park>,
    pub delivered_ids: Mutex<HashSet<String>>,
}

impl FakeRuntime {
    pub fn events(&self) -> Vec<&'static str> {
        locked(&self.state).events.clone()
    }

    pub fn replies(&self) -> Vec<String> {
        locked(&self.state).replies.clone()
    }

    pub fn stored(&self) -> Option<StoredReply> {
        locked(&self.state).stored.clone()
    }

    pub fn fail(&self, fault: Fault) {
        locked(&self.script).faults.insert(fault);
    }

    fn fails(&self, fault: Fault) -> bool {
        locked(&self.script).faults.contains(&fault)
    }

    fn record(&self, event: &'static str) {
        locked(&self.state).events.push(event);
    }

    fn transition(&self, state: ReplyState) {
        if let Some(stored) = &mut locked(&self.state).stored {
            stored.state = state;
        }
    }
}

pub fn stored_reply(context: &MessageContext, staging: Staging) -> StoredReply {
    StoredReply {
        reply: Reply {
            canonical_message_id: context.canonical_message_id.clone(),
            user_id: context.user_id.clone(),
            room_id: context.room_id.clone(),
            thread_id: context.thread_id.clone(),
            thread_scope: context.thread_scope,
            client_request_id: format!("request:{}", context.canonical_message_id),
            rich_text: false,
            reply_text: staging.reply_text,
            content: staging.content,
        },
        state: ReplyState::Staged,
    }
}

impl PolicyReplier for FakeRuntime {
    async fn send_reply_with_policy(
        &self,
        _context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> bool {
        locked(&self.state).replies.push(message.to_owned());
        if self.fails(Fault::HangProgress) && policy.request_phase == "progress" {
            std::future::pending::<()>().await;
        }
        !self.fails(Fault::Reply)
    }
}

impl Runtime for FakeRuntime {
    type OutboxError = String;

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

    fn load_reply(
        &self,
        _context: &MessageContext,
    ) -> impl Future<Output = Result<Option<StoredReply>, String>> + Send {
        self.record("load");
        if self.fails(Fault::Load) {
            return ready(Err("outbox unavailable".to_owned()));
        }
        ready(Ok(self.stored()))
    }

    async fn stage_reply(
        &self,
        context: &MessageContext,
        staging: Staging,
    ) -> Result<StoredReply, String> {
        self.park.check(Checkpoint::Stage).await;
        self.record("stage");
        if self.fails(Fault::Stage) {
            return Err("stage failed".to_owned());
        }
        let mut state = locked(&self.state);
        let stored = state
            .stored
            .get_or_insert_with(|| stored_reply(context, staging))
            .clone();
        Ok(stored)
    }

    async fn mark_reply_delivered(&self, _context: &MessageContext) -> bool {
        self.park.check(Checkpoint::Mark).await;
        self.record("mark");
        let ok = !self.fails(Fault::Mark);
        if ok {
            self.transition(ReplyState::Delivered);
        }
        ok
    }

    async fn clear_reply(&self, _context: &MessageContext) -> bool {
        self.park.check(Checkpoint::Clear).await;
        self.record("clear");
        let ok = !self.fails(Fault::Clear);
        if ok {
            self.transition(ReplyState::Finalized);
        }
        ok
    }

    async fn send_answer(&self, _context: &MessageContext, outgoing: Outgoing<'_>) -> Delivery {
        self.record("send");
        let outcome = locked(&self.script).send;
        let request_id = outgoing.reply.reply.client_request_id.clone();
        if outcome.is_some_and(DeliveryOutcome::is_confirmed) {
            let fresh = locked(&self.delivered_ids).insert(request_id.clone());
            let mut state = locked(&self.state);
            state.sent.push((outgoing.reply.clone(), outgoing.mention));
            if fresh {
                state.deliveries.push(request_id);
            }
        }
        self.park.check(Checkpoint::Send).await;
        match outcome {
            Some(o) => Confirmed::of(o).ok_or(Unconfirmed::Conflict),
            None => Err(Unconfirmed::Unknown),
        }
    }

    async fn outbox_failure(&self, _context: &MessageContext, _error: &String) {
        self.record("outbox_failure");
    }

    async fn report_usage_failure(&self, _context: &MessageContext) {
        self.record("usage_failure");
    }

    async fn report_unconfirmed(&self, _context: &MessageContext, failure: Unconfirmed) {
        self.record(match failure {
            Unconfirmed::Conflict => "conflict",
            Unconfirmed::NotSent => "not_sent",
            Unconfirmed::Permanent => "permanent",
            Unconfirmed::Unknown => "unknown",
        });
    }

    fn mention_answer(
        &self,
        _context: &MessageContext,
        answer: String,
    ) -> impl Future<Output = String> + Send {
        self.record("mention_answer");
        ready(format!("@tester\n\n{answer}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appended {
    pub session_id: String,
    pub prompt: String,
    pub answer: String,
    pub model: String,
    pub key: String,
    pub input_tokens: i64,
    pub persona: Option<String>,
}

#[derive(Default)]
pub struct MemoryState {
    pub session: Session,
    pub loads: usize,
    pub appended: Vec<Appended>,
    pub applied: HashSet<String>,
    pub turn_count: i64,
    pub compactions: Vec<i64>,
    pub compact_script: VecDeque<bool>,
    pub admission_limit: i64,
    pub faults: HashSet<Fault>,
}

#[derive(Default)]
pub struct FakeMemory {
    pub state: Mutex<MemoryState>,
    pub park: Arc<Park>,
}

impl Memory for Arc<FakeMemory> {
    fn load(&self, _session_id: &str) -> impl Future<Output = Result<Session, StoreError>> + Send {
        let mut state = locked(&self.state);
        state.loads += 1;
        if state.faults.contains(&Fault::SessionLoad) {
            return ready(Err(StoreError::Closed));
        }
        ready(Ok(state.session.clone()))
    }

    async fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        _deadline: Instant,
        _claim: Option<Arc<EffectClaim>>,
    ) -> Result<(), SessionError> {
        self.park.check(Checkpoint::BeforeTurn).await;
        {
            let mut state = locked(&self.state);
            if state.faults.contains(&Fault::Append) || state.faults.contains(&Fault::Count) {
                return Err(SessionError::IdentityRequired);
            }
            if state.faults.contains(&Fault::SessionMissing) {
                return Err(SessionError::MetadataNotFound);
            }
            if state.applied.insert(exchange.idempotency_key.to_owned()) {
                state.appended.push(Appended {
                    session_id: exchange.session_id.to_owned(),
                    prompt: exchange.prompt.to_owned(),
                    answer: exchange.answer.to_owned(),
                    model: exchange.model.to_owned(),
                    key: exchange.idempotency_key.to_owned(),
                    input_tokens: exchange.usage.input,
                    persona: exchange.persona.map(str::to_owned),
                });
                state.turn_count += 1;
            }
        }
        self.park.check(Checkpoint::AfterTurn).await;
        Ok(())
    }

    fn compact(
        &self,
        request: PreGeneration<'_>,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        let mut state = locked(&self.state);
        state.compactions.push(request.input_tokens);
        if request.require_budget && state.faults.contains(&Fault::Compact) {
            return ready(Err(StoreError::Closed));
        }
        ready(Ok(state.compact_script.pop_front().unwrap_or(false)))
    }

    fn admission_limit(&self, _model: &str) -> i64 {
        locked(&self.state).admission_limit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    Count,
    Estimate,
}

pub type Results = VecDeque<Result<CompletionResult, GenerationError>>;
pub type Counts = Mutex<VecDeque<Result<u64, BoxError>>>;
pub type Estimate = Result<Vec<Duration>, BoxError>;
pub type Estimates = Mutex<VecDeque<Estimate>>;

#[derive(Default)]
pub struct FakeGenerator {
    pub results: Mutex<Results>,
    pub requests: Mutex<Vec<CompletionRequest>>,
    pub counts: Option<Counts>,
    pub counted: Mutex<Vec<CompletionRequest>>,
    pub first_count: Option<(Notify, Notify)>,
    pub estimates: Option<Estimates>,
    pub hang: bool,
    pub stall: Option<Stall>,
    pub delay: Duration,
    pub started: Notify,
    pub video: bool,
}

impl FakeGenerator {
    pub fn answering(results: Vec<Result<CompletionResult, GenerationError>>) -> Self {
        Self {
            results: Mutex::new(results.into()),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn counting(mut self, counts: Vec<Result<u64, BoxError>>) -> Self {
        self.counts = Some(Mutex::new(counts.into()));
        self
    }

    #[must_use]
    pub fn estimating(mut self, estimates: Vec<Estimate>) -> Self {
        self.estimates = Some(Mutex::new(estimates.into()));
        self
    }

    pub fn requests(&self) -> Vec<CompletionRequest> {
        locked(&self.requests).clone()
    }

    pub fn counted(&self) -> Vec<CompletionRequest> {
        locked(&self.counted).clone()
    }
}

impl Generator for FakeGenerator {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
        _operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            locked(&self.requests).push(request.clone());
            self.started.notify_one();
            if self.hang {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(self.delay).await;
            let next = locked(&self.results).pop_front();
            next.unwrap_or_else(|| Ok(answer("default answer")))
        })
    }

    fn input_token_counter(&self) -> Option<&dyn InputTokenCounter> {
        self.counts.as_ref().map(|_| self as &dyn InputTokenCounter)
    }

    fn video_estimator(&self) -> Option<&dyn VideoEstimator> {
        self.estimates.as_ref().map(|_| self as &dyn VideoEstimator)
    }

    fn supports_video_input(&self) -> bool {
        self.video
    }
}

impl InputTokenCounter for FakeGenerator {
    fn count_input_tokens<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
    ) -> Counting<'a> {
        Box::pin(async move {
            let first = {
                let mut counted = locked(&self.counted);
                counted.push(request.clone());
                counted.len() == 1
            };
            if first && let Some((reached, release)) = &self.first_count {
                reached.notify_one();
                release.notified().await;
            }
            if self.stall == Some(Stall::Count) {
                std::future::pending::<()>().await;
            }
            let next = self
                .counts
                .as_ref()
                .and_then(|counts| locked(counts).pop_front());
            next.unwrap_or(Ok(100))
        })
    }
}

impl VideoEstimator for FakeGenerator {
    fn estimate_video_durations<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
    ) -> Estimating<'a> {
        Box::pin(async move {
            if self.stall == Some(Stall::Estimate) {
                std::future::pending::<()>().await;
            }
            let next = self
                .estimates
                .as_ref()
                .and_then(|estimates| locked(estimates).pop_front());
            next.unwrap_or_else(|| Ok(vec![Duration::from_secs(60); request.videos.len()]))
        })
    }
}

pub fn settings() -> Settings {
    let schema: Map<String, Value> = serde_json::from_str(SCHEMA).expect("response schema");
    Settings {
        generation_timeout: Duration::from_secs(30),
        vision_timeout: Duration::from_secs(20),
        grounding_timeout: Duration::from_secs(5),
        first_notice_delay: Duration::from_hours(1),
        second_notice_delay: Duration::from_hours(2),
        append_timeout: Duration::from_secs(5),
        image_vision_min_budget: Duration::ZERO,
        chat_model: CHAT_MODEL.to_owned(),
        image_model: Some(IMAGE_MODEL.to_owned()),
        native_web_search: false,
        response_schema: schema,
    }
}

pub fn fixed_clock() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_784_416_141)
}

pub fn composer(clock: fn() -> SystemTime, skill: &str) -> Arc<Composer> {
    let prompts = Arc::new(Store::from_yaml(PROMPTS).expect("prompts"));
    let personas = Store::from_yaml(PERSONAS).expect("personas");
    let composer = Composer::new(prompts, &personas, skill, guard(true, None)).expect("composer");
    Arc::new(composer.with_clock(clock))
}

pub struct Harness {
    pub controller: Controller<FakeRuntime, Arc<FakeMemory>>,
    pub generator: Arc<FakeGenerator>,
    pub memory: Arc<FakeMemory>,
    pub metrics: Arc<Metrics>,
}

pub struct Build {
    pub generator: FakeGenerator,
    pub settings: Settings,
    pub grounder: Option<Arc<dyn chatbot_provider::websearch::Grounder>>,
    pub composer_clock: fn() -> SystemTime,
    pub skill: &'static str,
}

impl Default for Build {
    fn default() -> Self {
        Self {
            generator: FakeGenerator::default(),
            settings: settings(),
            grounder: None,
            composer_clock: fixed_clock,
            skill: "",
        }
    }
}

pub fn parts<M>(generator: &Arc<FakeGenerator>, memory: M, metrics: &Arc<Metrics>) -> Parts<M> {
    let renderer = Renderer::from_yaml(RENDERER, LabelCatalog::from_yaml(LABELS).expect("labels"))
        .expect("renderer");
    Parts {
        generator: Arc::clone(generator) as Arc<dyn Generator>,
        composer: composer(fixed_clock, ""),
        guard: guard(true, None),
        memory,
        renderer: Arc::new(renderer),
        messages: Arc::new(Catalog::from_yaml(MESSAGES).expect("messages")),
        metrics: Arc::clone(metrics),
        grounder: None,
    }
}

impl Build {
    pub fn harness(self) -> Harness {
        let generator = Arc::new(self.generator);
        let memory = Arc::new(FakeMemory::default());
        let metrics = Arc::new(Metrics::default());
        let parts = Parts {
            composer: composer(self.composer_clock, self.skill),
            grounder: self.grounder,
            ..parts(&generator, Arc::clone(&memory), &metrics)
        };
        let controller =
            Controller::new(parts, self.settings, FakeRuntime::default()).expect("controller");
        Harness {
            controller,
            generator,
            memory,
            metrics,
        }
    }
}

pub fn message(key: &str) -> String {
    Catalog::from_yaml(MESSAGES)
        .expect("messages")
        .get(key, &[])
}

pub fn metrics_text(metrics: &Metrics) -> String {
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    String::from_utf8(metrics.render(&scrape)).expect("UTF-8 metrics")
}

pub fn metric_line(metrics: &Metrics, prefix: &str) -> Option<String> {
    metrics_text(metrics)
        .lines()
        .find(|line| line.starts_with(prefix))
        .map(str::to_owned)
}

impl chatbot_features::types::GuardReporter for FakeRuntime {
    async fn guard_failure(&self, _context: &MessageContext, error: &CheckError) {
        self.record("guard_failure");
        locked(&self.state).guard_failures.push(error.clone());
    }
}
