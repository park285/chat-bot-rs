use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{Future, ready};
use std::io;
use std::mem;
use std::num::NonZeroUsize;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_admin::audit::AuditLog;
use chatbot_commands::adminchat::Chat;
use chatbot_commands::answer;
use chatbot_commands::chatstats::{EventPage, JobLimits, Summarizer, SummaryCursors};
use chatbot_commands::image::observed;
use chatbot_commands::question::{self, Policy, Retention, Rotation, state_targets};
use chatbot_commands::sessioncmd::{self, Limits};
use chatbot_draw::Creator;
use chatbot_emoticon::{Emoticons, Settings as EmoticonSettings};
use chatbot_features::abuse::StateTracker;
use chatbot_features::irisreply::{ReplyTransport, TransportError};
use chatbot_features::promptcomposer::Composer;
use chatbot_features::questionhelp;
use chatbot_features::response::{LabelCatalog, Renderer};
use chatbot_features::types::IncomingMessage;
use chatbot_guard::promptguard::{BlockingGuard, Config, Guard};
use chatbot_market::stock::GenerateError;
use chatbot_media::longtext::EventReader;
use chatbot_media::profile::{NicknameProjection, RoomDirectory, Roster};
use chatbot_media::{ChunkFetcher, FetchError, ImageDownloader};
use chatbot_mentioninbox::{AccessPolicy, StateRepository};
use chatbot_observability::Metrics;
use chatbot_observability::health::{
    Dependencies, Dependency, DependencyFuture, ProbeError, Probes,
};
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, ContextWindowResolver, Generation, Generator,
};
use chatbot_provider::config::{Command, Draw, GuardEscalation, Pool};
use chatbot_quota::Enforcer;
use chatbot_quota::usage;
use chatbot_session::messages::Catalog;
use chatbot_session::prompt::Store;
use chatbot_session::{Catalog as SessionCatalog, CompactionSettings, MemoryOptions, MetadataRepo};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::userprefs;
use chatbot_state::testsupport::{TempState, guard_config};
use iris_client::webhook::ROOM_TYPE_DIRECT_CHAT;
use iris_client::{
    MediaChunkRequest, MediaChunkResponse, MemberInfo, MemberListResponse,
    NicknameHistorySearchResponse, QueryMemberStatsRequest, QueryRecentMessagesRequest,
    RecentMessage, ReplyAcceptedResponse, ReplyMeta, ReplyPayload, ReplyStatusSnapshot,
    RoomEventRecord, RoomEventsQuery, StatsResponse,
};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::{Sent, Transport};
use crate::access::AccessLists;
use crate::assembly::{Extras, Help, MentionInbox, Parts, Service};
use crate::commands::hangang::HangangReport;
use crate::commands::help::CardGate;
use crate::commands::stock::StockCards;
use crate::core::{Stores, Wiring};
use crate::options::Options;
use crate::ports::Ports;
use crate::queuefull::Windows;

const PROMPTS: &str = include_str!("../../../../configs/prompts.ko.yml");
const PERSONAS: &str = include_str!("../../../../configs/personas.yml");
const LABELS: &str = include_str!("../../../../configs/ui_labels.yml");
const RENDERER: &str = include_str!("../../../../configs/response_renderer.yml");
const SCHEMA: &str = include_str!("../../../../configs/schemas/bot.json");
pub const IMAGE_MODEL: &str = "vision-model";
pub const ANSWER: &str = "고양이 사진입니다";
pub const ROOM: &str = "505";
pub const USER: &str = "12345";
const GIF: &str = "image/gif";

static RULES: LazyLock<Arc<Guard>> = LazyLock::new(|| {
    let config = Config {
        enabled: true,
        use_embedded_defaults: true,
        ..guard_config()
    };
    Arc::new(Guard::new(config).expect("prompt guard rules"))
});

fn shared_guard() -> BlockingGuard {
    BlockingGuard::new(Arc::clone(&RULES), NonZeroUsize::MIN, secs(5))
}

pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub struct Recorder {
    pub upstream: std::sync::OnceLock<Arc<dyn Generator>>,
    pub requests: Mutex<Vec<CompletionRequest>>,
}

impl Generator for Recorder {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        locked(&self.requests).push(request.clone());
        if let Some(upstream) = self.upstream.get() {
            return upstream.generate(request, deadline, operation);
        }
        let text = json!({"response_mode": "answer", "answer_body": ANSWER});
        Box::pin(ready(Ok(CompletionResult {
            text: text.to_string(),
            model: IMAGE_MODEL.to_owned(),
            ..CompletionResult::default()
        })))
    }
}

pub fn gif(seed: u8) -> Vec<u8> {
    let mut data = vec![seed; 64];
    data[..6].copy_from_slice(b"GIF89a");
    data
}

#[derive(Default)]
pub struct IrisState {
    pub transport: Transport,
    pub recent: Mutex<Option<Vec<RecentMessage>>>,
    pub chunks: Mutex<Vec<MediaChunkRequest>>,
    pub fail_chunks: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Default)]
pub struct FakeIris(pub Arc<IrisState>);

impl FakeIris {
    pub fn sent(&self) -> Vec<Sent> {
        self.0.transport.sent()
    }

    pub fn chunks(&self) -> Vec<MediaChunkRequest> {
        locked(&self.0.chunks).clone()
    }
}

fn unavailable() -> io::Error {
    io::Error::other("not available in the fixture")
}

impl ReplyTransport for FakeIris {
    fn send(
        &self,
        room: &str,
        payload: ReplyPayload<'_>,
        meta: &ReplyMeta,
    ) -> impl Future<Output = Result<ReplyAcceptedResponse, TransportError>> + Send {
        self.0.transport.send(room, payload, meta)
    }

    fn reply_status(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<ReplyStatusSnapshot, TransportError>> + Send {
        self.0.transport.reply_status(request_id)
    }
}

impl ChunkFetcher for FakeIris {
    fn fetch_chunk(
        &self,
        request: &MediaChunkRequest,
    ) -> impl Future<Output = Result<MediaChunkResponse, FetchError>> + Send {
        locked(&self.0.chunks).push(request.clone());
        if self
            .0
            .fail_chunks
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return ready(Err(FetchError::from(unavailable())));
        }
        let seed = u8::try_from(request.source_log_id() % 200).unwrap_or(1);
        let data = gif(seed);
        let mut response = MediaChunkResponse::default();
        response.total_length = i64::try_from(data.len()).unwrap_or(i64::MAX);
        response.mime_type = GIF.to_owned();
        response.sha256 = chatbot_platform::digest::sha256_hex(&data);
        response.chunk = data.into();
        response.eof = true;
        response.media_count = 1;
        ready(Ok(response))
    }
}

impl chatbot_commands::chatstats::Analytics for FakeIris {
    type Error = io::Error;

    fn recent_messages(
        &self,
        _request: &QueryRecentMessagesRequest,
    ) -> impl Future<Output = Result<Vec<RecentMessage>, io::Error>> + Send {
        ready(locked(&self.0.recent).clone().ok_or_else(unavailable))
    }

    fn member_stats(
        &self,
        _request: &QueryMemberStatsRequest,
    ) -> impl Future<Output = Result<StatsResponse, io::Error>> + Send {
        ready(Err(unavailable()))
    }

    fn members(
        &self,
        _chat_id: i64,
    ) -> impl Future<Output = Result<Vec<MemberInfo>, io::Error>> + Send {
        ready(
            locked(&self.0.recent)
                .as_ref()
                .map(|_| Vec::new())
                .ok_or_else(unavailable),
        )
    }

    fn user_events_before(
        &self,
        _page: EventPage,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, io::Error>> + Send {
        ready(Err(unavailable()))
    }
}

impl EventReader for FakeIris {
    fn room_events(
        &self,
        _query: &RoomEventsQuery,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, FetchError>> + Send {
        ready(Err(FetchError::from(unavailable())))
    }
}

impl RoomDirectory for FakeIris {
    type Error = io::Error;

    fn members(
        &self,
        _chat_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, io::Error>> + Send {
        ready(Err(unavailable()))
    }

    fn members_refreshing_profile(
        &self,
        _chat_id: i64,
        _user_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, io::Error>> + Send {
        ready(Err(unavailable()))
    }

    fn latest_nickname_events(
        &self,
        _chat_id: i64,
        _user_id: i64,
        _limit: u64,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, io::Error>> + Send {
        ready(Err(unavailable()))
    }

    fn search_nickname_exact(
        &self,
        _chat_id: i64,
        _name: &str,
        _limit: u64,
    ) -> impl Future<Output = Result<NicknameHistorySearchResponse, io::Error>> + Send {
        ready(Err(unavailable()))
    }
}

#[derive(Clone)]
pub struct Unused;

impl HangangReport for Unused {
    type Error = Infallible;

    fn report(&self) -> impl Future<Output = Result<String, Infallible>> + Send {
        ready(Ok(String::new()))
    }
}

impl StockCards for Unused {
    fn generate(
        &self,
        _query: &str,
    ) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send {
        ready(Ok(include_bytes!(
            "../../../features/src/questionhelp/assets/commands-basic.png"
        )
        .to_vec()))
    }
}

impl CardGate for Unused {
    type Error = Infallible;

    fn allow(
        &self,
        _room_id: &str,
        _user_id: &str,
    ) -> impl Future<Output = Result<bool, Infallible>> + Send {
        ready(Ok(true))
    }
}

impl Windows for Unused {
    type Error = Infallible;

    fn reserve(
        &self,
        _key: &str,
        _token: &str,
        _ttl: Duration,
    ) -> impl Future<Output = Result<bool, Infallible>> + Send {
        ready(Ok(true))
    }

    fn release(
        &self,
        _key: &str,
        _token: &str,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        ready(Ok(()))
    }
}

struct Up;

impl Dependency for Up {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        Box::pin(async { Ok(()) })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        Box::pin(async {})
    }
}

pub struct TestPorts;

impl Ports for TestPorts {
    type Iris = FakeIris;
    type Hangang = Unused;
    type Stock = Unused;
    type Windows = Unused;
    type Cards = Unused;
}

const fn secs(value: u64) -> Duration {
    Duration::from_secs(value)
}

const fn pool() -> Pool {
    Pool {
        workers: 2,
        queue_capacity: 32,
        attempt_timeout: secs(60),
        max_queue_age: secs(30),
        cleanup_timeout: secs(15),
        finalize_concurrency: 4,
        finalize_capacity: 132,
    }
}

fn answer_settings() -> answer::Settings {
    let schema: Map<String, Value> = serde_json::from_str(SCHEMA).expect("response schema");
    answer::Settings {
        generation_timeout: secs(30),
        vision_timeout: secs(60),
        grounding_timeout: secs(5),
        first_notice_delay: Duration::from_hours(1),
        second_notice_delay: Duration::from_hours(2),
        append_timeout: secs(5),
        image_vision_min_budget: secs(1),
        chat_model: "chat-model".to_owned(),
        image_model: Some(IMAGE_MODEL.to_owned()),
        native_web_search: false,
        response_schema: schema,
    }
}

pub fn options() -> Options {
    Options {
        command: Command {
            workers: 4,
            queue_capacity: 128,
            max_queue_age: secs(30),
            ask_timeout: secs(195),
            image_timeout: secs(135),
            stock_timeout: secs(30),
            cleanup_timeout: secs(15),
            finalize_concurrency: 4,
            finalize_capacity: 132,
        },
        summary: pool(),
        draw: Draw {
            enabled: false,
            pool: pool(),
            primary_timeout: secs(30),
            cleanup_reserve: secs(5),
        },
        answer: answer_settings(),
        sessions: Limits {
            max_count: 50,
            max_list: 20,
            max_pinned: 10,
        },
        lookup_timeout: secs(5),
    }
}

fn fixed_clock() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_784_416_141)
}

fn memory(state: &TempState) -> chatbot_session::Store {
    let options = MemoryOptions {
        generator: None,
        patch_model: "patch-model".to_owned(),
        default_model: "chat-model".to_owned(),
        patch_timeout: secs(5),
        guard: Arc::new(Guard::new(guard_config()).expect("memory guard")),
        context_windows: ContextWindowResolver::new(&BTreeMap::new(), None),
        compaction: CompactionSettings::from(&pool()),
    };
    chatbot_session::Store::start(Arc::clone(&state.db), Duration::from_hours(1), options)
        .expect("session memory")
}

fn stores(state: &TempState) -> Stores {
    let db = &state.db;
    let usage = usage::Repository::new(Arc::clone(db));
    let escalation = GuardEscalation {
        window: Duration::from_mins(10),
        threshold: 3,
        base_mute: Duration::from_mins(1),
        max_mute: Duration::from_hours(1),
    };
    let dependencies = Dependencies {
        valkey: Arc::new(Up),
        iris: Arc::new(Up),
        state: Arc::new(Up),
    };
    Stores {
        sessions: sessioncmd::Stores {
            db: Arc::clone(db),
            catalog: Arc::new(SessionCatalog::new(Arc::clone(db), Duration::from_hours(1))),
            metadata: Arc::new(MetadataRepo::new(Arc::clone(db))),
            replies: usage.clone(),
        },
        memory: memory(state),
        questions: question::Replies::new(usage, secs(5)),
        preferences: userprefs::Store::new(Arc::clone(db)),
        escalation: Some(StateTracker::new(Arc::clone(db), escalation)),
        quota: None,
        audit: AuditLog::new(Arc::clone(db), 100, Duration::from_hours(24)),
        status: Arc::new(Probes::new(dependencies, secs(2), Duration::from_mins(1))),
    }
}

struct Common {
    state: TempState,
    iris: FakeIris,
    generator: Arc<Recorder>,
    metrics: Arc<Metrics>,
    messages: Arc<Catalog>,
}

impl Common {
    async fn open() -> Self {
        Self {
            state: TempState::open().await,
            iris: FakeIris::default(),
            generator: Arc::new(Recorder::default()),
            metrics: Arc::new(Metrics::default()),
            messages: super::catalog(),
        }
    }

    fn db(&self) -> Arc<StateDb> {
        Arc::clone(&self.state.db)
    }

    fn wiring(&self, access: AccessLists) -> Wiring<TestPorts> {
        Wiring {
            iris: self.iris.clone(),
            stores: stores(&self.state),
            access,
            windows: Unused,
            messages: Arc::clone(&self.messages),
            metrics: Arc::clone(&self.metrics),
            guard: shared_guard(),
            media: ImageDownloader::new().expect("image downloader"),
            projection: NicknameProjection::new(self.db()),
        }
    }

    fn answer(&self) -> answer::Parts<chatbot_session::Store> {
        let prompts = Arc::new(Store::from_yaml(PROMPTS).expect("prompts"));
        let personas = Store::from_yaml(PERSONAS).expect("personas");
        let composer = Composer::new(prompts, &personas, "", shared_guard()).expect("composer");
        let labels = LabelCatalog::from_yaml(LABELS).expect("labels");
        let renderer = Renderer::from_yaml(RENDERER, labels).expect("renderer");
        answer::Parts {
            generator: Arc::clone(&self.generator) as Arc<dyn Generator>,
            composer: Arc::new(composer.with_clock(fixed_clock)),
            guard: shared_guard(),
            memory: memory(&self.state),
            renderer: Arc::new(renderer),
            messages: Arc::clone(&self.messages),
            metrics: Arc::clone(&self.metrics),
            grounder: None,
        }
    }

    fn summarizer(&self) -> Summarizer {
        Summarizer {
            generator: Arc::clone(&self.generator) as Arc<dyn Generator>,
            guard: shared_guard(),
            prompts: Arc::new(Store::from_yaml(PROMPTS).expect("prompts")),
            metrics: Arc::clone(&self.metrics),
            cursors: SummaryCursors::new(self.db()),
            model: "summary-model".to_owned(),
            limits: JobLimits::new(secs(60), secs(30)).expect("summary limits"),
        }
    }

    fn retention(&self) -> Retention {
        let policy = Policy::new(30, Duration::from_millis(200)).expect("retention policy");
        Retention::new(
            Rotation::new(state_targets(&self.state.db)),
            policy,
            Arc::clone(&self.metrics) as Arc<dyn question::SaturationObserver>,
        )
    }

    fn drawing(&self, creator: Creator) -> chatbot_draw::Parts {
        chatbot_draw::Parts {
            creator: Arc::new(creator),
            states: chatbot_draw::StateStore::new(self.db()),
            quota: Arc::new(Enforcer::new(self.db(), 5)),
            prompts: Arc::new(Store::from_yaml(PROMPTS).expect("prompts")),
            guard: shared_guard(),
            messages: Arc::clone(&self.messages),
            metrics: Arc::clone(&self.metrics),
        }
    }

    fn mention_inbox(&self) -> MentionInbox {
        MentionInbox {
            store: StateRepository::new(self.db(), Arc::clone(&self.metrics) as _),
            access: AccessPolicy::new(&[""; 0], &[]),
        }
    }

    fn parts(&self, setup: &mut Setup) -> Parts<TestPorts> {
        let help = setup.help.take();
        Parts {
            answer: self.answer(),
            draw: setup.creator.take().map(|creator| self.drawing(creator)),
            observed: Arc::new(observed::StateStore::new(self.db(), observed::TTL)),
            summarizer: self.summarizer(),
            roster: Arc::new(mem::take(&mut setup.roster)),
            admin_chat: setup.admin_chat.take(),
            mentions: setup.mention_inbox.then(|| self.mention_inbox()),
            retention: Arc::new(self.retention()),
            extras: Extras {
                hangang: None,
                emoticons: Arc::new(Emoticons::open(
                    self.db(),
                    EmoticonSettings::default(),
                    None,
                )),
                stock: setup.stock.then_some(Unused),
                help_text: help
                    .as_ref()
                    .map_or_else(String::new, |help| help.plaintext().to_owned()),
                help: help.map(|help| Help {
                    cards: help.cards().to_vec(),
                    gate: Unused,
                }),
            },
        }
    }
}

pub struct Setup {
    pub options: Options,
    pub access: AccessLists,
    pub creator: Option<Creator>,
    pub stock: bool,
    pub mention_inbox: bool,
    pub help: Option<questionhelp::Help>,
    pub roster: Roster,
    pub admin_chat: Option<Chat>,
    pub escalation: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            options: options(),
            access: AccessLists::default(),
            creator: None,
            stock: false,
            mention_inbox: false,
            help: None,
            roster: Roster::default(),
            admin_chat: None,
            escalation: true,
        }
    }
}

pub struct Fixture {
    pub service: Service<TestPorts>,
    pub iris: FakeIris,
    pub generator: Arc<Recorder>,
    pub metrics: Arc<Metrics>,
    pub state: TempState,
}

impl Fixture {
    pub async fn start(mut setup: Setup) -> Self {
        let common = Common::open().await;
        let mut wiring = common.wiring(mem::take(&mut setup.access));
        if !setup.escalation {
            wiring.stores.escalation = None;
        }
        let parts = common.parts(&mut setup);
        let service = Service::start(wiring, parts, setup.options).expect("service starts");
        Self {
            service,
            iris: common.iris,
            generator: common.generator,
            metrics: common.metrics,
            state: common.state,
        }
    }

    pub fn requests(&self) -> Vec<CompletionRequest> {
        locked(&self.generator.requests).clone()
    }

    pub fn bodies(&self) -> Vec<String> {
        self.iris.sent().into_iter().map(|sent| sent.body).collect()
    }

    pub async fn until(&self, reached: impl Fn(&Self) -> bool + Sync) {
        tokio::time::timeout(secs(30), async {
            while !reached(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "condition not reached: sent {:?}, requests {}",
                self.bodies(),
                self.requests().len()
            )
        });
    }

    pub fn idle(&self) -> bool {
        self.service.handle.pools.active().all(|lane| {
            let in_flight = lane.executor_snapshot().in_flight;
            let totals = lane.totals();
            let finished: u64 = totals
                .attempts
                .entries()
                .iter()
                .map(|(_, count)| count)
                .sum();
            let discarded: u64 = totals
                .discarded
                .entries()
                .iter()
                .map(|(_, count)| count)
                .sum();
            in_flight == 0 && totals.admissions.accepted == finished + discarded
        })
    }

    pub async fn close(self) {
        let failures = self.service.close(Instant::now() + secs(30)).await;
        assert_eq!(failures, Vec::new());
        self.state.close().await;
    }
}

pub fn message(id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        text: text.to_owned(),
        room_id: ROOM.to_owned(),
        user_id: USER.to_owned(),
        sender_name: "보낸이".to_owned(),
        chat_log_id: format!("{id}0"),
        room_type: ROOM_TYPE_DIRECT_CHAT.to_owned(),
        message_type: "1".to_owned(),
        message_id: format!("message-{id}"),
        canonical_message_id: format!("canonical-{id}"),
        source_generation_id: Some(3),
        raw_source_log_id: Some(2),
        source_log_id: id.parse().ok(),
        ..IncomingMessage::default()
    }
}

pub fn photo(id: &str, text: &str) -> IncomingMessage {
    IncomingMessage {
        message_type: "2".to_owned(),
        attachment: r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#
            .to_owned(),
        ..message(id, text)
    }
}
