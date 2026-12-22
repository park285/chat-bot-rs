use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chatbot_state::storage::statedb::{self, Tx};
use chatbot_state::storage::webhook_inbox::{BoxError, DrawEvidence, RecoveryReconciler};
use chatbot_state::testsupport::valkey;
use http::Request;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;
use workercontract::{
    ExecutorSnapshot, QueueSnapshot, QueueTarget, QueueValues, Registration, SampleTime, Totals,
    WorkerTotals,
};

use super::super::Production;
use super::super::serve::admission;
use super::super::{Assembly, AssemblyError, Core, Foundation};
use super::support::{Fixture, Outcome, run};
use crate::app::Drain;
use crate::app::tests::cert::{self, Identity};
use crate::app::tests::support::{Dispatched, PATIENCE, WEBHOOK_TOKEN, body, h3_client, signed};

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

struct Recording {
    dispatched: Arc<Dispatched>,
    drained: Arc<AtomicBool>,
}

fn memory_worker(id: &str) -> Registration {
    Registration {
        worker_id: id.to_owned(),
        queue_target: QueueTarget::Memory,
        per_job_deadline_validated: true,
        executor: Some(Box::new(|| Some(ExecutorSnapshot::default()))),
        queue: Some(Box::new(|| {
            QueueSnapshot::current(QueueValues::default(), SampleTime::now())
        })),
        totals: Totals::Snapshot(Box::new(WorkerTotals::default)),
    }
}

impl Assembly for Recording {
    type Dispatcher = Dispatched;

    fn assemble(
        self,
        foundation: &Foundation,
    ) -> impl Future<Output = Result<Core<Dispatched>, AssemblyError>> + Send {
        let workers = ["command", "draw", "summary", "compaction"]
            .into_iter()
            .filter(|id| *id != "draw" || foundation.config.workers.draw.enabled)
            .map(memory_worker)
            .collect();
        let drained = self.drained;
        std::future::ready(Ok(Core {
            dispatcher: self.dispatched,
            reconciler: Arc::new(NoDraws),
            workers,
            admin: None,
            session_locker: None,
            drains: vec![Drain::new("bot", move |_deadline| {
                drained.store(true, Ordering::SeqCst);
                std::future::ready(Ok(()))
            })],
        }))
    }
}

struct Listener {
    fixture: Fixture,
    identity: Identity,
    port: u16,
}

impl Listener {
    async fn prepare(valkey: &str) -> Self {
        let mut fixture = Fixture::new();
        let identity = cert::localhost(fixture.directory.path());
        let port = UdpSocket::bind("127.0.0.1:0")
            .and_then(|socket| socket.local_addr())
            .expect("pick a free port")
            .port();
        let ca = identity.ca_file.to_str().expect("ca path");
        let cert = identity.cert_file.to_str().expect("cert path");
        fixture
            .set("VALKEY_URL", &format!("redis://{valkey}/0"))
            .set("IRIS_WEBHOOK_TOKEN", WEBHOOK_TOKEN)
            .set("IRIS_BASE_URL", "https://127.0.0.1:9")
            .set("IRIS_H3_CA_FILE", ca)
            .set("CHATBOTRS_H3_ADDR", &format!("127.0.0.1:{port}"))
            .set("CHATBOTRS_H3_CERT_FILE", cert)
            .set(
                "CHATBOTRS_H3_KEY_FILE",
                identity.key_file.to_str().expect("key path"),
            );
        let db = statedb::open(fixture.state_db_path().into())
            .await
            .expect("open state");
        statedb::record_fresh_origin(&db)
            .await
            .expect("record origin");
        db.close().await.expect("close state");
        fixture.init_messages().await;
        Self {
            fixture,
            identity,
            port,
        }
    }

    async fn deliver(&self, serving: &JoinHandle<Outcome>, id: &str) -> Option<iris_h3::Client> {
        let client = h3_client(
            &self.identity,
            SocketAddr::from(([127, 0, 0, 1], self.port)),
        );
        let deadline = tokio::time::Instant::now() + PATIENCE * 6;
        while tokio::time::Instant::now() < deadline && !serving.is_finished() {
            let (head, payload) =
                signed(&format!("localhost:{}", self.port), id, body(id, "hello")).into_parts();
            let request =
                Request::from_parts(head, http_body_util::Full::new(Bytes::from(payload)));
            let sent = client.send(request).await;
            if sent.is_ok_and(|response| response.head.status.is_success()) {
                return Some(client);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }
}

#[tokio::test]
async fn serving_delivers_webhooks_to_the_assembled_dispatcher_and_drains_on_shutdown() {
    if valkey::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");
    let listener = Listener::prepare(&address).await;
    let dispatched = Arc::new(Dispatched::default());
    let drained = Arc::new(AtomicBool::new(false));
    let assembly = Recording {
        dispatched: Arc::clone(&dispatched),
        drained: Arc::clone(&drained),
    };
    let shutdown = CancellationToken::new();
    let serving = tokio::spawn(run(
        listener.fixture.env(),
        &["chat-bot"],
        assembly,
        shutdown.clone(),
    ));
    let Some(client) = listener.deliver(&serving, "message-serve-1").await else {
        shutdown.cancel();
        let outcome = serving.await.expect("serving task");
        panic!(
            "webhook was not accepted: exit {} {}",
            outcome.code, outcome.stderr
        );
    };
    assert_eq!(dispatched.wait_for(1).await, ["message:message-serve-1"]);
    client.close().await;
    shutdown.cancel();
    let Outcome { code, stderr, .. } = serving.await.expect("serving task");
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(drained.load(Ordering::SeqCst));
}

#[tokio::test]
async fn cancelled_bootstrap_names_the_failed_stage_once() {
    let fixture = Fixture::new();
    let shutdown = CancellationToken::new();
    shutdown.cancel();
    let outcome = run(fixture.env(), &["chat-bot"], Production, shutdown).await;
    assert_eq!(outcome.code, 1, "{}", outcome.stderr);
    assert_eq!(
        outcome.stderr.matches("build runtime bootstrap").count(),
        1,
        "{}",
        outcome.stderr
    );
    assert!(
        outcome
            .stderr
            .contains("\"error\":\"build app: build runtime bootstrap: bootstrap valkey: "),
        "{}",
        outcome.stderr
    );
}

#[derive(Debug, PartialEq, Eq)]
struct MentionWiring {
    recorder: bool,
    delivery: bool,
}

struct InspectMentions {
    wiring: oneshot::Sender<MentionWiring>,
    shutdown: CancellationToken,
}

impl Assembly for InspectMentions {
    type Dispatcher = <Production as Assembly>::Dispatcher;

    async fn assemble(
        self,
        foundation: &Foundation,
    ) -> Result<Core<Self::Dispatcher>, AssemblyError> {
        let recorder = admission(foundation)?.is_some();
        let core = Production.assemble(foundation).await?;
        let delivery = core.dispatcher.controllers.mentions.is_some();
        self.wiring
            .send(MentionWiring { recorder, delivery })
            .expect("report mention wiring");
        self.shutdown.cancel();
        Ok(core)
    }
}

#[tokio::test]
async fn mention_inbox_switch_decides_whether_recorder_and_delivery_are_wired() {
    if valkey::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");
    for enabled in [false, true] {
        let mut listener = Listener::prepare(&address).await;
        listener
            .fixture
            .set("MENTION_INBOX_ENABLED", &enabled.to_string());
        let (wiring, wired) = oneshot::channel();
        let shutdown = CancellationToken::new();
        let assembly = InspectMentions {
            wiring,
            shutdown: shutdown.clone(),
        };
        let outcome = run(listener.fixture.env(), &["chat-bot"], assembly, shutdown).await;
        assert_eq!((outcome.code, outcome.stderr.as_str()), (0, ""));
        assert_eq!(
            wired.await.expect("assembled"),
            MentionWiring {
                recorder: enabled,
                delivery: enabled,
            }
        );
    }
}

async fn serve_once(listener: &Listener) -> Outcome {
    run(
        listener.fixture.env(),
        &["chat-bot"],
        Production,
        CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn failed_assembly_releases_the_state_database() {
    if valkey::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");
    let mut listener = Listener::prepare(&address).await;
    let empty = listener.fixture.directory.path().join("no-schemas");
    std::fs::create_dir(&empty).expect("create empty schema directory");
    listener
        .fixture
        .set("RESPONSE_SCHEMA_DIR", empty.to_str().expect("utf-8 path"));
    let outcome = serve_once(&listener).await;
    assert_eq!(outcome.code, 1, "{}", outcome.stderr);
    assert!(
        outcome.stderr.contains(
            "\"error\":\"build app: build bot service: build bot core: build structured output runtime: load bot schema: "
        ),
        "{}",
        outcome.stderr
    );
    let db = statedb::open(listener.fixture.state_db_path().into())
        .await
        .expect("reopen state");
    assert_eq!(
        statedb::read_origin(&db).await.expect("origin").disposition,
        "fresh"
    );
    db.close().await.expect("close state");
}

#[tokio::test]
async fn serving_requires_a_recorded_state_origin() {
    if valkey::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");
    let listener = Listener::prepare(&address).await;
    std::fs::remove_dir_all(listener.fixture.directory.path().join("state")).expect("clear state");
    std::fs::create_dir(listener.fixture.directory.path().join("state")).expect("recreate state");
    std::fs::set_permissions(
        listener.fixture.directory.path().join("state"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("restrict state");
    listener.fixture.init_messages().await;
    let outcome = serve_once(&listener).await;
    assert_eq!(outcome.code, 1, "{}", outcome.stderr);
    assert!(
        outcome
            .stderr
            .contains("\"error\":\"build app: prepare bot init: "),
        "{}",
        outcome.stderr
    );
}
