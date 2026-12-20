mod iris;

use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Generation, Generator, TokenUsage,
};
use chatbot_service::assembly::Service;
use chatbot_state::storage::statedb;
use chatbot_state::testsupport::valkey;
use http::Request;
use iris_client::webhook::{WebhookMention, WebhookRequest};
use serde_json::{Value, json};
use sqlitedb::rusqlite::{Connection, OpenFlags};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use super::super::production::{self, Bot};
use super::super::{Assembly, AssemblyError, Clients, Core, Foundation};
use super::support::{Fixture, Outcome, command, run};
use crate::app::tests::cert::{self, Identity};
use crate::app::tests::support::{WEBHOOK_TOKEN, h3_client, signed};
use iris::FakeIris;

const ANSWER: &str = "부팅 검증 답변";
const PATIENCE: Duration = Duration::from_secs(30);
const ROOM: &str = "81";
const PHOTO: &str = r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#;

#[derive(Default)]
struct Answering {
    requests: Mutex<Vec<CompletionRequest>>,
}

impl Answering {
    fn images(&self) -> Vec<usize> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|request| request.input_images.len())
            .collect()
    }
}

impl Generator for Answering {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        _deadline: Instant,
        _operation: Option<&'a str>,
    ) -> Generation<'a> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.clone());
        let text = json!({"response_mode": "answer", "answer_body": ANSWER});
        Box::pin(std::future::ready(Ok(CompletionResult {
            text: text.to_string(),
            model: request.model.clone().unwrap_or_default(),
            usage: TokenUsage {
                input: 12,
                output: 5,
                total: 17,
                ..TokenUsage::default()
            },
            usage_reported: true,
            ..CompletionResult::default()
        })))
    }
}

struct Faked(Arc<Answering>);

impl Assembly for Faked {
    type Dispatcher = Service<Bot>;

    fn assemble(
        self,
        foundation: &Foundation,
    ) -> impl Future<Output = Result<Core<Service<Bot>>, AssemblyError>> + Send {
        let clients = Clients {
            generator: self.0,
            ..foundation.clients.clone()
        };
        production::assemble(foundation, clients)
    }
}

struct Booted {
    fixture: Fixture,
    identity: Identity,
    port: u16,
    iris: FakeIris,
    generator: Arc<Answering>,
    user: String,
}

impl Booted {
    async fn customize_messages(fixture: &Fixture) {
        fixture.init_messages().await;
        let custom = fixture.file("disabled.txt", "방 전용 설정 완료");
        let edit = [
            "chat-bot",
            "templates",
            "set",
            "1",
            "boot",
            "tester",
            "room",
            "bot.thread.disabled",
            &custom,
            ROOM,
        ];
        let result = command(fixture.env(), &edit).await;
        assert_eq!(result.code, 0, "{}", result.stderr);
    }

    async fn prepare(valkey: &str) -> Self {
        let mut fixture = Fixture::new();
        let identity = cert::localhost(fixture.directory.path());
        let iris = FakeIris::start(&identity);
        let port = UdpSocket::bind("127.0.0.1:0")
            .and_then(|socket| socket.local_addr())
            .expect("pick a free port")
            .port();
        let ca = identity.ca_file.to_str().expect("ca path");
        let cert = identity.cert_file.to_str().expect("cert path");
        fixture
            .set("VALKEY_URL", &format!("redis://{valkey}/0"))
            .set("IRIS_WEBHOOK_TOKEN", WEBHOOK_TOKEN)
            .set("IRIS_BASE_URL", &iris.base_url())
            .set("IRIS_H3_CA_FILE", ca)
            .set("IRIS_H3_SERVER_NAME", "localhost")
            .set("WEB_SEARCH_MODE", "disabled")
            .set("MENTION_INBOX_ENABLED", "true")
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
        Self::customize_messages(&fixture).await;
        Self {
            fixture,
            identity,
            port,
            iris,
            generator: Arc::new(Answering::default()),
            user: unique_user(),
        }
    }

    fn serve(&self, shutdown: &CancellationToken) -> JoinHandle<Outcome> {
        tokio::spawn(run(
            self.fixture.env(),
            &["chat-bot"],
            Faked(Arc::clone(&self.generator)),
            shutdown.clone(),
        ))
    }

    fn client(&self) -> iris_h3::Client {
        h3_client(
            &self.identity,
            SocketAddr::from(([127, 0, 0, 1], self.port)),
        )
    }

    async fn deliver(
        &self,
        client: &iris_h3::Client,
        serving: &JoinHandle<Outcome>,
        event: &WebhookRequest,
    ) {
        let id = event.message_id.clone();
        let payload = serde_json::to_vec(event).expect("encode webhook");
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline && !serving.is_finished() {
            let (head, body) =
                signed(&format!("localhost:{}", self.port), &id, payload.clone()).into_parts();
            let request = Request::from_parts(head, http_body_util::Full::new(Bytes::from(body)));
            let sent = client.send(request).await;
            if sent.is_ok_and(|response| response.head.status.is_success()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("webhook {id} was not accepted");
    }

    fn count(&self, sql: &str) -> i64 {
        let connection = Connection::open_with_flags(
            self.fixture.state_db_path(),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open state read-only");
        connection
            .query_row(sql, [], |row| row.get(0))
            .expect("count rows")
    }

    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                self.iris.recorded.replies()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn replies_since(&self, seen: usize) -> Vec<Value> {
        self.iris.recorded.replies().split_off(seen)
    }

    async fn exchange(
        &self,
        client: &iris_h3::Client,
        serving: &JoinHandle<Outcome>,
        request: &WebhookRequest,
    ) -> Vec<Value> {
        let id = request.message_id.as_str();
        let seen = self.iris.recorded.replies().len();
        self.deliver(client, serving, request).await;
        self.completed(id).await;
        self.until(id, |booted| !booted.replies_since(seen).is_empty())
            .await;
        let replies = self.replies_since(seen);
        assert!(
            replies.iter().all(|reply| reply["room"] == ROOM),
            "{id}: {replies:?}"
        );
        replies
    }

    async fn completed(&self, id: &str) {
        let sql = format!(
            "SELECT count(*) FROM iris_webhook_inbox WHERE message_id = 'message:{id}' AND status = 'completed'"
        );
        self.until(id, |booted| booted.count(&sql) == 1).await;
    }
}

fn unique_user() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .subsec_nanos();
    format!("{}{nanos}", std::process::id())
}

impl Booted {
    fn event(&self, id: &str, text: &str, log: i64) -> WebhookRequest {
        WebhookRequest {
            route: "chatbotrs".to_owned(),
            message_id: id.to_owned(),
            text: text.to_owned(),
            room: ROOM.to_owned(),
            sender: "검증".to_owned(),
            user_id: self.user.clone(),
            chat_log_id: log.to_string(),
            room_type: "DirectChat".to_owned(),
            message_type: "1".to_owned(),
            ..WebhookRequest::default()
        }
    }

    fn photo(&self, id: &str, text: &str, log: i64) -> WebhookRequest {
        WebhookRequest {
            message_type: "2".to_owned(),
            attachment: PHOTO.to_owned(),
            source_log_id: log,
            raw_source_log_id: Some(log),
            source_generation_id: Some(3),
            ..self.event(id, text, log)
        }
    }

    fn mention(&self, id: &str, log: i64) -> WebhookRequest {
        WebhookRequest {
            room_type: "MultiChat".to_owned(),
            mentions: vec![WebhookMention {
                user_id: "77".to_owned(),
                nickname: "친구".to_owned(),
                at: vec![0],
                len: 3,
            }],
            ..self.event(id, "@친구 안녕", log)
        }
    }
}

fn texts(replies: &[Value]) -> Vec<String> {
    replies
        .iter()
        .map(|reply| reply["data"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn help_cards(replies: &[Value]) -> Vec<usize> {
    replies
        .iter()
        .filter(|reply| reply["type"] == "image_multiple")
        .map(|reply| reply["images"].as_array().map_or(0, Vec::len))
        .collect()
}

fn help_plaintext(replies: &[Value]) -> bool {
    replies.iter().any(|reply| {
        reply["clientRequestId"]
            .as_str()
            .is_some_and(|id| id.ends_with("question-help-plaintext:0"))
    })
}

impl Booted {
    async fn commands(&self, client: &iris_h3::Client, serving: &JoinHandle<Outcome>) {
        for (request, answered) in [
            (self.event("boot-ask", "!질문 부팅 확인", 7100), true),
            (
                self.photo("boot-image", "!질문 이 사진 설명해줘", 7101),
                true,
            ),
            (self.event("boot-session", "!세션", 7102), false),
        ] {
            let replies = self.exchange(client, serving, &request).await;
            let carries = texts(&replies).iter().any(|text| text.contains(ANSWER));
            assert_eq!(carries, answered, "{}: {replies:?}", request.message_id);
        }
        let toggle = self.event("boot-toggle", "!질문 스레드 끄기", 7107);
        let replies = self.exchange(client, serving, &toggle).await;
        assert!(
            texts(&replies)
                .iter()
                .any(|text| text == "방 전용 설정 완료")
        );
        assert_eq!(self.generator.images(), vec![0, 1]);
        assert_eq!(self.iris.recorded.chunks(), 1);
    }

    async fn help(&self, client: &iris_h3::Client, serving: &JoinHandle<Outcome>) {
        let seen = self.iris.recorded.replies().len();
        self.exchange(client, serving, &self.event("boot-help", "!도움", 7103))
            .await;
        self.until("help cards", |booted| {
            !help_cards(&booted.replies_since(seen)).is_empty()
        })
        .await;
        assert_eq!(help_cards(&self.replies_since(seen)), vec![3]);
        let again = self
            .exchange(client, serving, &self.event("boot-help-2", "!도움", 7104))
            .await;
        assert!(help_plaintext(&again), "{again:?}");
        assert_eq!(help_cards(&again), Vec::<usize>::new());
    }

    async fn observe(&self, client: &iris_h3::Client, serving: &JoinHandle<Outcome>) {
        let seen = self.iris.recorded.replies().len();
        let observed = "SELECT count(*) FROM observed_image_context";
        let before = self.count(observed);
        self.deliver(client, serving, &self.photo("boot-observed", "", 7105))
            .await;
        self.completed("boot-observed").await;
        assert_eq!(self.replies_since(seen), Vec::<Value>::new());
        assert_eq!(self.count(observed), before + 1);
        self.deliver(client, serving, &self.mention("boot-mention", 7106))
            .await;
        self.completed("boot-mention").await;
        assert_eq!(
            self.count("SELECT count(*) FROM mention_inbox_items WHERE target_user_id = '77'"),
            1
        );
    }

    async fn stored(&self) {
        assert_eq!(
            self.count("SELECT count(*) FROM iris_webhook_inbox WHERE status = 'completed'"),
            8
        );
        assert!(self.count("SELECT count(*) FROM session_metadata") >= 1);
        self.until("stored turns, staged replies and usage", |booted| {
            booted.count("SELECT count(*) FROM session_context_items") >= 2
                && booted.count("SELECT count(*) FROM question_reply_outbox") >= 2
                && booted.count("SELECT count(*) FROM ai_usage_ledger") >= 2
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_production_assembly_answers_real_webhooks_and_drains_on_shutdown() {
    if valkey::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");
    let booted = Booted::prepare(&address).await;
    let shutdown = CancellationToken::new();
    let serving = booted.serve(&shutdown);
    let client = booted.client();
    booted.commands(&client, &serving).await;
    booted.help(&client, &serving).await;
    booted.observe(&client, &serving).await;
    booted.stored().await;
    client.close().await;
    let budget = booted
        .fixture
        .load()
        .expect("config")
        .workers
        .shutdown_timeout;
    let stopping = Instant::now();
    shutdown.cancel();
    let Outcome { code, stderr, .. } = serving.await.expect("serving task");
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(stopping.elapsed() < budget, "{:?}", stopping.elapsed());
    booted.iris.stop().await;
}
