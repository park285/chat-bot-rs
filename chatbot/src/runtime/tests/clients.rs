use std::sync::Arc;

use chatbot_platform::analytics::{Observation, Recorder};
use chatbot_platform::observability::{Metrics, Moment, Scrape};
use chatbot_platform::promptguard::{CheckRequest, Enforcement, Source};
use chatbot_provider::config::{Config, WebSearch as SearchMode};
use chatbot_provider::websearch::Grounder;
use chatbot_state::testsupport::logs::Logs;
use iris_client::webhook::SignatureVersionDiagnostics;
use workercontract::{
    ExecutorSnapshot, QueueSnapshot, QueueTarget, QueueValues, Registration, RegistryBuilder,
    SampleTime, Totals, WorkerTotals,
};

use super::super::clients::{Clients, Inputs, WebSearch};
use super::super::workers;
use super::support::Fixture;
use crate::app::tests::cert;

struct Discard;

impl Recorder for Discard {
    fn record(&self, _observation: Observation) {}
}

pub(in crate::runtime) fn fixture() -> Fixture {
    let mut fixture = Fixture::new();
    let identity = cert::localhost(fixture.directory.path());
    fixture.set("IRIS_BASE_URL", "https://127.0.0.1:9").set(
        "IRIS_H3_CA_FILE",
        identity.ca_file.to_str().expect("ca path"),
    );
    fixture
}

pub(in crate::runtime) fn load(fixture: &Fixture) -> Config {
    fixture.load().unwrap_or_else(|error| panic!("{error:?}"))
}

pub(in crate::runtime) async fn build(
    config: &Config,
    metrics: &Arc<Metrics>,
) -> Result<Clients, String> {
    Clients::build(Inputs {
        config,
        metrics,
        recorder: Arc::new(Discard),
        credentials: None,
    })
    .await
    .map_err(|error| chatbot_platform::errorchain::Chain(&error).to_string())
}

fn metrics_text(metrics: &Metrics) -> String {
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    String::from_utf8(metrics.render(&scrape)).expect("UTF-8 metrics")
}

#[tokio::test]
async fn default_configuration_builds_every_boundary_client() {
    let fixture = fixture();
    let config = load(&fixture);
    let metrics = Arc::new(Metrics::default());
    let (logs, guard) = Logs::capture();
    let clients = build(&config, &metrics).await.expect("build clients");
    drop(guard);
    assert_eq!(logs.count("prompt_guard_policy_loaded"), 1);
    assert!(clients.openai.is_some());
    assert!(clients.gemini_image.is_some());
    assert!(clients.image_grounding.is_none());
    assert!(clients.stock.is_none());
    assert!(matches!(clients.web_search, WebSearch::Native));
    clients
        .guard
        .check(CheckRequest {
            text: "hello there",
            source: Source::UserPrompt,
            enforcement: Enforcement::Interactive,
        })
        .expect("guard check");
    let text = metrics_text(&metrics);
    assert!(
        text.lines()
            .any(|line| line.starts_with("chat_bot_guard_evaluations_total{")
                && line.contains("user_prompt")),
        "{text}"
    );
}

#[tokio::test]
async fn image_grounding_client_exists_only_for_enabled_openai_draw() {
    let metrics = Arc::new(Metrics::default());
    let mut openai_draw = fixture();
    openai_draw.set("IMAGE_PROVIDER", "openai");
    let config = load(&openai_draw);
    let clients = build(&config, &metrics).await.expect("build openai draw");
    assert!(clients.openai.is_some());
    assert!(clients.image_grounding.is_some());
    assert!(clients.gemini_image.is_none());

    let mut disabled = config;
    disabled.workers.draw.enabled = false;
    let clients = build(&disabled, &metrics)
        .await
        .expect("build disabled draw");
    assert!(clients.openai.is_some());
    assert!(clients.image_grounding.is_none());
    assert!(clients.gemini_image.is_none());
}

#[tokio::test]
async fn provider_attempts_reach_the_attempt_metrics() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind provider");
    let address = listener.local_addr().expect("provider address");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0_u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
            let _ = tokio::io::AsyncWriteExt::write_all(
                &mut stream,
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        }
    });
    let metrics = Arc::new(Metrics::default());
    let mut environment = fixture();
    environment
        .set("WEB_SEARCH_MODE", "anthropic_messages")
        .set("WEB_SEARCH_ANTHROPIC_BASE_URL", "https://search.example")
        .set("WEB_SEARCH_ANTHROPIC_API_KEY", "search-fixture-value")
        .set("WEB_SEARCH_ANTHROPIC_MODEL", "claude-sonnet-4-5");
    let mut config = load(&environment);
    if let SearchMode::AnthropicMessages(search) = &mut config.web_search {
        search.base_url = format!("http://{address}");
    }
    let clients = build(&config, &metrics).await.expect("grounded");
    let WebSearch::Grounded(grounder) = &clients.web_search else {
        panic!("grounded web search expected");
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    assert!(grounder.ground("query", deadline).await.is_err());
    let text = metrics_text(&metrics);
    assert!(
        text.lines()
            .any(|line| line.starts_with("chat_bot_llm_attempts_total{") && !line.ends_with(" 0")),
        "{text}"
    );
}

#[tokio::test]
async fn web_search_follows_the_configured_mode() {
    let metrics = Arc::new(Metrics::default());
    let mut disabled = fixture();
    disabled.set("WEB_SEARCH_MODE", "disabled");
    let clients = build(&load(&disabled), &metrics).await.expect("disabled");
    assert!(matches!(clients.web_search, WebSearch::Disabled));
    let mut grounded = fixture();
    grounded
        .set("WEB_SEARCH_MODE", "anthropic_messages")
        .set("WEB_SEARCH_ANTHROPIC_BASE_URL", "https://search.example")
        .set("WEB_SEARCH_ANTHROPIC_API_KEY", "search-fixture-value")
        .set("WEB_SEARCH_ANTHROPIC_MODEL", "claude-sonnet-4-5");
    let mut config = load(&grounded);
    let clients = build(&config, &metrics).await.expect("grounded");
    assert!(matches!(clients.web_search, WebSearch::Grounded(_)));
    if let SearchMode::AnthropicMessages(search) = &mut config.web_search {
        search.base_url = "http://[::1".to_owned();
    }
    let Err(error) = build(&config, &metrics).await else {
        panic!("invalid grounding base URL accepted");
    };
    assert!(
        error.starts_with("build web search: create anthropic messages grounder"),
        "{error}"
    );
}

#[tokio::test]
async fn chat_generator_follows_the_configured_provider() {
    let metrics = Arc::new(Metrics::default());
    let mut anthropic = fixture();
    anthropic
        .set("CHAT_PROVIDER", "anthropic")
        .set("ANTHROPIC_API_KEY", "anthropic-fixture-value")
        .set("CHAT_MODEL", "claude-sonnet-4-5");
    let config = load(&anthropic);
    let clients = build(&config, &metrics).await.expect("anthropic");
    assert!(matches!(clients.web_search, WebSearch::Native));
    assert!(clients.openai.is_none());
    assert!(clients.gemini_image.is_some());
    let mut gemini = fixture();
    gemini
        .set("CHAT_PROVIDER", "gemini")
        .set("GEMINI_API_KEY", "gemini-fixture-value")
        .set("CHAT_MODEL", "gemini-2.5-flash");
    build(&load(&gemini), &metrics).await.expect("gemini");
}

#[tokio::test]
async fn vertex_requires_valid_credentials_file() {
    let mut vertex = fixture();
    vertex
        .set("CHAT_PROVIDER", "vertex")
        .set("GOOGLE_CLOUD_PROJECT", "fixture-project")
        .set("GOOGLE_CLOUD_LOCATION", "global")
        .set("CHAT_MODEL", "gemini-2.5-flash");
    let config = load(&vertex);
    let metrics = Arc::new(Metrics::default());
    let Err(missing) = build(&config, &metrics).await else {
        panic!("vertex without credentials accepted");
    };
    assert_eq!(
        missing,
        "build chat generator: select chat generator: create native vertex ai generator: GOOGLE_APPLICATION_CREDENTIALS is required"
    );
    let incomplete = vertex.file("adc.json", r#"{"type":"authorized_user"}"#);
    let Err(wrong) = Clients::build(Inputs {
        config: &config,
        metrics: &metrics,
        recorder: Arc::new(Discard),
        credentials: Some(incomplete.into()),
    })
    .await
    else {
        panic!("incomplete credentials accepted");
    };
    let wrong = chatbot_platform::errorchain::Chain(&wrong).to_string();
    assert!(
        wrong.starts_with(
            "build chat generator: select chat generator: create native vertex ai generator: "
        ),
        "{wrong}"
    );
}

#[tokio::test]
async fn missing_hangang_comments_are_rejected() {
    let fixture = fixture();
    let mut config = load(&fixture);
    config.hangang.comments_path = fixture.directory.path().join("absent.yml");
    let Err(error) = build(&config, &Arc::new(Metrics::default())).await else {
        panic!("missing comments accepted");
    };
    assert!(
        error.starts_with("build hangang reporter: load hangang comments: "),
        "{error}"
    );
}

fn worker(id: &str) -> Registration {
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

fn register(config: &Config, ids: &[&str]) -> Result<(), String> {
    let profile = config.workers.profile.clone();
    let checker = Arc::new(workercontract::ProfileFileChecker::new(
        &profile,
        std::time::SystemTime::now(),
    ));
    let mut builder = RegistryBuilder::new(profile.clone(), checker);
    workers::register(
        &mut builder,
        &profile,
        ids.iter().copied().map(worker).collect(),
    )
    .map_err(|error| chatbot_platform::errorchain::Chain(&error).to_string())
}

#[test]
fn worker_registrations_must_match_the_profile() {
    let config = load(&fixture());
    assert!(config.workers.draw.enabled, "fixture profile enables draw");
    assert_eq!(
        register(&config, &["command", "draw", "summary", "compaction"]),
        Ok(())
    );
    assert_eq!(
        register(&config, &["draw", "summary", "compaction"]),
        Err("worker command has no managed pool".to_owned())
    );
    assert_eq!(
        register(&config, &["command", "draw", "summary"]),
        Err("worker compaction has no managed pool".to_owned())
    );
    assert_eq!(
        register(&config, &["command", "draw", "summary", "compaction", "compaction"]),
        Err("register compaction worker: workercontract: worker registry: compaction: duplicate worker".to_owned())
    );
}
