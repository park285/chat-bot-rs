use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chatbot_admin::audit::AuditLog;
use chatbot_platform::analytics;
use chatbot_platform::observability::Metrics;
use chatbot_provider::config::{self, Config};
use chatbot_state::inbox::{Dispatcher, Job, Outcome};
use chatbot_state::storage::statedb::{self, StateDb, Tx};
use chatbot_state::storage::webhook_inbox::{BoxError, DrawEvidence, RecoveryReconciler};
use chatbot_state::testsupport::TempState;
use envutil::Env;
use http::{HeaderMap, Method, Request, StatusCode, header};
use iris_client::HEADER_IRIS_MESSAGE_ID;
use iris_client::webhook::WebhookRequest;
use iris_client::webhooksign::sign_request;
use iris_h3::{Client, ClientOptions, QuicSettings};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, oneshot};
use tokio_util::bytes::Bytes;
use workercontract::{
    ExecutorSnapshot, LoadedProfile, PROFILE_FILE_ENV, ProfileFileChecker, QueueSnapshot,
    QueueTarget, QueueValues, Registration, RegistryBuilder, SampleTime, Totals, WorkerTotals,
};

use super::super::{
    App, Dependency, DependencyFuture, MetricsSettings, Parts, ProbeError, Settings,
};
use super::cert::{self, Identity};

pub const WEBHOOK_TOKEN: &str = "test-webhook-token";
pub const METRICS_TOKEN: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm";
pub const PATIENCE: Duration = Duration::from_secs(5);
const PROFILE: &str =
    include_str!("../../../../chatbot-provider/src/config/testdata/stack-worker-profile.json");

#[derive(Default)]
pub struct Dispatched {
    ids: Mutex<Vec<String>>,
    deferring: AtomicBool,
    children: Mutex<Vec<oneshot::Sender<Outcome>>>,
    gate: Mutex<Option<Arc<Notify>>>,
}

impl Dispatched {
    pub fn ids(&self) -> Vec<String> {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn hold(&self) -> Arc<Notify> {
        let gate = Arc::new(Notify::new());
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&gate));
        gate
    }

    pub fn defer_children(&self) {
        self.deferring.store(true, Ordering::SeqCst);
    }

    pub fn finish_children(&self, outcome: Outcome) {
        let children =
            std::mem::take(&mut *self.children.lock().unwrap_or_else(PoisonError::into_inner));
        for child in children {
            child.send(outcome).ok();
        }
    }

    pub async fn wait_for(&self, count: usize) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.ids().len() < count && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.ids()
    }
}

impl Dispatcher for Dispatched {
    fn dispatch(&self, job: Job) -> impl Future<Output = ()> + Send {
        if self.deferring.load(Ordering::SeqCst) {
            let (finish, child) = oneshot::channel();
            job.processing.defer(child);
            self.children
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(finish);
        }
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(job.message_id);
        let gate = self
            .gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
        }
    }
}

struct NoDraws;

impl RecoveryReconciler for NoDraws {
    fn reconcile_inbox_draws(
        &self,
        _tx: &Tx<'_>,
        _message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError> {
        Ok(DrawEvidence::default())
    }
}

#[derive(Default)]
pub struct Clients {
    pub iris: Arc<Probe>,
    pub valkey: Arc<Probe>,
}

#[derive(Default)]
pub struct Probe {
    pub failing: AtomicBool,
    pub stalled: AtomicBool,
    pub pings: AtomicUsize,
    pub closed: AtomicBool,
}

impl Dependency for Probe {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        self.pings.fetch_add(1, Ordering::SeqCst);
        let failing = self.failing.load(Ordering::SeqCst);
        let stalled = self.stalled.load(Ordering::SeqCst);
        Box::pin(async move {
            if stalled {
                std::future::pending::<()>().await;
            }
            if failing {
                Err(ProbeError::from("dependency unavailable"))
            } else {
                Ok(())
            }
        })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        self.closed.store(true, Ordering::SeqCst);
        Box::pin(async {})
    }
}

pub fn profile(directory: &Path) -> LoadedProfile {
    let path = directory.join("profile.json");
    std::fs::write(&path, PROFILE).expect("write profile");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("restrict profile");
    Config::load_profile(&Env::from_pairs([(PROFILE_FILE_ENV, path.as_os_str())]))
        .expect("load worker profile")
}

pub fn registry(profile: LoadedProfile) -> RegistryBuilder {
    let checker = Arc::new(ProfileFileChecker::new(&profile, SystemTime::now()));
    let mut builder = RegistryBuilder::new(profile, checker);
    for worker in ["command", "draw", "summary", "compaction"] {
        builder
            .register(Registration {
                worker_id: worker.to_owned(),
                queue_target: QueueTarget::Memory,
                per_job_deadline_validated: true,
                executor: Some(Box::new(|| Some(ExecutorSnapshot::default()))),
                queue: Some(Box::new(|| {
                    QueueSnapshot::current(QueueValues::default(), SampleTime::now())
                })),
                totals: Totals::Snapshot(Box::new(WorkerTotals::default)),
            })
            .expect("register memory worker");
    }
    builder
}

pub fn inbox() -> config::Inbox {
    config::Inbox {
        workers: 1,
        prefetch_capacity: 2,
        attempt_timeout: Duration::from_secs(2),
        max_queue_age: Duration::from_secs(5),
        cleanup_timeout: Duration::from_secs(2),
        finalize_concurrency: 1,
        finalize_capacity: 3,
        poll_interval: Duration::from_millis(5),
        claim_batch_size: 2,
        processing_lease: Duration::from_secs(30),
        retry_base_delay: Duration::from_hours(1),
        max_attempts: 3,
        terminal_retention: Duration::from_hours(192),
        prune_interval: Duration::from_mins(1),
        prune_batch_size: 100,
        prune_max_batches: 2,
        admit_timeout: Duration::from_secs(30),
        dedup_ttl: Duration::from_mins(10),
        dedup_timeout: Duration::from_secs(30),
        max_body_bytes: 1 << 20,
    }
}

pub fn settings(identity: &Identity) -> Settings {
    Settings {
        metrics: MetricsSettings {
            enabled: true,
            public: true,
            listen: Some("127.0.0.1:0".to_owned()),
            auth_token: config::Secret::new(METRICS_TOKEN.to_owned()),
        },
        ready: config::Ready {
            cache_ttl: Duration::from_secs(10),
            timeout: Duration::from_secs(1),
            runtime_public: true,
        },
        ready_runtime_withheld: false,
        http: config::HttpTimeouts {
            read_header: Duration::from_secs(5),
            read: Duration::from_secs(5),
            shutdown: Duration::from_secs(1),
        },
        h3: config::H3Server {
            addr: "127.0.0.1:0".to_owned(),
            cert_file: identity.cert_file.clone(),
            key_file: identity.key_file.clone(),
        },
        webhook_token: config::Secret::new(WEBHOOK_TOKEN.to_owned()),
        inbox: inbox(),
        session: config::Session {
            ttl: Duration::from_hours(24),
            max_count: 20,
            max_pinned: 10,
            max_list_size: 20,
            append_timeout: Duration::from_secs(3),
        },
        worker_shutdown: Duration::from_secs(30),
    }
}

pub struct Harness {
    pub state: TempState,
    pub app: Arc<App>,
    pub dispatched: Arc<Dispatched>,
    pub clients: Clients,
    pub identity: Identity,
    _directory: TempDir,
}

impl Harness {
    pub async fn start(adjust: impl FnOnce(&mut Settings)) -> Self {
        Self::start_with(adjust, |_| {}).await
    }

    pub async fn start_with(
        adjust: impl FnOnce(&mut Settings),
        extend: impl FnOnce(&mut Parts<Dispatched>),
    ) -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let identity = cert::localhost(directory.path());
        let mut settings = settings(&identity);
        adjust(&mut settings);
        let state = TempState::open().await;
        statedb::record_fresh_origin(&state.db)
            .await
            .expect("record origin");
        let dispatched = Arc::new(Dispatched::default());
        let clients = Clients::default();
        let mut parts = parts(&state.db, &dispatched, &clients, directory.path());
        extend(&mut parts);
        let app = App::start(parts, settings).await.expect("start app");
        Self {
            state,
            app: Arc::new(app),
            dispatched,
            clients,
            identity,
            _directory: directory,
        }
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        count(&self.state.db, sql).await
    }
}

pub fn parts(
    db: &Arc<StateDb>,
    dispatched: &Arc<Dispatched>,
    clients: &Clients,
    directory: &Path,
) -> Parts<Dispatched> {
    let profile = profile(directory);
    let checker = Arc::new(ProfileFileChecker::new(&profile, SystemTime::now()));
    let analytics = Arc::new(analytics::Repository::new(Arc::clone(db)));
    let iris: Arc<dyn Dependency> = clients.iris.clone();
    let valkey: Arc<dyn Dependency> = clients.valkey.clone();
    Parts {
        db: Arc::clone(db),
        dispatcher: Arc::clone(dispatched),
        reconciler: Arc::new(NoDraws),
        writer: Arc::new(analytics::Writer::start(Arc::clone(&analytics))),
        analytics,
        registry: registry(profile),
        checker,
        audit: AuditLog::new(Arc::clone(db), 500, Duration::from_hours(720)),
        iris: Some(iris),
        valkey: Some(valkey),
        metrics: Arc::new(Metrics::default()),
        admin: None,
        sampler: None,
        mention_prune: None,
        admission: None,
        session_locker: None,
        drains: Vec::new(),
    }
}

pub async fn count(db: &StateDb, sql: &'static str) -> i64 {
    db.read(move |connection| {
        connection
            .query_row(sql, [], |row| row.get(0))
            .map_err(|source| sqlitedb::Error::Sqlite {
                action: "count rows",
                source,
            })
    })
    .await
    .expect("count rows")
}

pub fn body(id: &str, text: &str) -> Vec<u8> {
    let request = WebhookRequest {
        message_id: id.to_owned(),
        text: text.to_owned(),
        room: "room".to_owned(),
        sender: "sender".to_owned(),
        user_id: "user-1".to_owned(),
        thread_id: "thread".to_owned(),
        ..WebhookRequest::default()
    };
    serde_json::to_vec(&request).expect("encode webhook request")
}

pub fn signed(authority: &str, id: &str, body: Vec<u8>) -> Request<Vec<u8>> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!("https://{authority}/webhook/iris"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(HEADER_IRIS_MESSAGE_ID, id)
        .body(body)
        .expect("webhook request");
    sign_request(&mut request, WEBHOOK_TOKEN).expect("sign webhook request");
    request
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

pub fn h3_client(identity: &Identity, address: SocketAddr) -> Client {
    let roots = iris_h3::parse_trust_anchors(identity.ca_pem.as_bytes()).expect("roots");
    let config = iris_h3::client_config(&roots, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: address.ip().to_string(),
            port: address.port(),
            server_name: Some("localhost".to_owned()),
            guard: None,
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

pub async fn send(client: &Client, request: Request<Vec<u8>>) -> Reply {
    let (parts, body) = request.into_parts();
    let request = Request::from_parts(parts, http_body_util::Full::new(Bytes::from(body)));
    let mut response = client.send(request).await.expect("send h3 request");
    let mut body = Vec::new();
    while let Some(chunk) = response.body.next().await.expect("read h3 body") {
        body.extend_from_slice(&chunk);
    }
    Reply {
        status: response.head.status,
        headers: response.head.headers,
        body,
    }
}

pub fn get(address: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Request<Vec<u8>> {
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(format!("https://localhost:{}{path}", address.port()));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(Vec::new()).expect("get request")
}

pub async fn http1(address: SocketAddr, path: &str, authorization: Option<&str>) -> Reply {
    let mut stream = TcpStream::connect(address).await.expect("connect listener");
    let auth =
        authorization.map_or_else(String::new, |value| format!("Authorization: {value}\r\n"));
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read response");
    parse_http1(&raw)
}

fn parse_http1(raw: &[u8]) -> Reply {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response head");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let code = status_line.split(' ').nth(1).expect("status code");
    let mut headers = HeaderMap::new();
    for line in lines {
        let (name, value) = line.split_once(": ").expect("header line");
        headers.append(
            header::HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            header::HeaderValue::from_str(value).expect("header value"),
        );
    }
    Reply {
        status: StatusCode::from_bytes(code.as_bytes()).expect("status"),
        headers,
        body: raw[split + 4..].to_vec(),
    }
}
