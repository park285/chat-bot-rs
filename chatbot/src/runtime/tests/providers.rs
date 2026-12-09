use std::sync::{Arc, Mutex, PoisonError};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::super::providers::{self, Endpoints};
use super::super::report;
use super::support::{Fixture, command};
use crate::config::Config;

const OPENAI_KEY: &str = "openai-readiness-canary";
const DEEPSEEK_KEY: &str = "deepseek-readiness-canary";
const PRIVATE_BODY: &str = "readiness-private-body-canary";
const REDIRECT_SECRET: &str = "redirect-secret-canary";
const PROFILE: &str = include_str!("../../config/testdata/stack-worker-profile.json");
const DRAW_ENABLED: &str = "\"draw\": {\n      \"executor\": {\"enabled\": true";
const DRAW_DISABLED: &str = "\"draw\": {\n      \"executor\": {\"enabled\": false";

type Seen = Arc<Mutex<Vec<(String, String)>>>;

struct Responder {
    address: String,
    seen: Seen,
}

impl Responder {
    async fn start(status: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind responder");
        let address = listener
            .local_addr()
            .expect("responder address")
            .to_string();
        let seen: Seen = Arc::default();
        let recorded = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let head = read_head(&mut stream).await;
                recorded
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(request_summary(&head));
                let body = format!("{PRIVATE_BODY} {OPENAI_KEY}");
                let response = format!(
                    "HTTP/1.1 {status} Status\r\nLocation: https://api.openai.com/redirected?token={REDIRECT_SECRET}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        Self { address, seen }
    }

    fn endpoints(&self) -> (String, String) {
        (
            format!("http://{}/openai/v1", self.address),
            format!("http://{}/deepseek/v1", self.address),
        )
    }

    fn seen(&self) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

async fn read_head(stream: &mut tokio::net::TcpStream) -> String {
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

fn request_summary(head: &str) -> (String, String) {
    let line = head.lines().next().unwrap_or_default().to_owned();
    let authorization = head
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.trim().to_owned())
        })
        .unwrap_or_default();
    (line, authorization)
}

fn config(provider: &str, image_provider: &str, draw: bool) -> Config {
    let mut fixture = Fixture::new();
    fixture
        .set("OPENAI_API_KEY", OPENAI_KEY)
        .set("DEEPSEEK_API_KEY", DEEPSEEK_KEY)
        .set("CHAT_PROVIDER", provider)
        .set("IMAGE_PROVIDER", image_provider);
    if provider == "deepseek" {
        fixture
            .set("WEB_SEARCH_MODE", "disabled")
            .set("CHAT_MODEL", "deepseek-chat");
    }
    if provider == "anthropic" {
        fixture
            .set("ANTHROPIC_API_KEY", "anthropic-readiness-canary")
            .set("CHAT_MODEL", "claude-sonnet-4-5");
    }
    let mut config = fixture.load().unwrap_or_else(|error| panic!("{error:?}"));
    config.workers.draw.enabled = draw;
    config
}

async fn check(config: &Config, responder: &Responder) -> Result<(), String> {
    let (openai, deepseek) = responder.endpoints();
    let endpoints = Endpoints {
        openai: &openai,
        deepseek: &deepseek,
    };
    let client = providers::client().expect("readiness client");
    providers::check(config, &client, &endpoints, None).await
}

fn openai() -> (String, String) {
    (
        "GET /openai/v1/models HTTP/1.1".to_owned(),
        format!("Bearer {OPENAI_KEY}"),
    )
}

fn deepseek() -> (String, String) {
    (
        "GET /deepseek/v1/models HTTP/1.1".to_owned(),
        format!("Bearer {DEEPSEEK_KEY}"),
    )
}

#[tokio::test]
async fn readiness_probes_only_the_authenticated_targets_in_use() {
    let cases = [
        ("anthropic", "gemini", false, vec![]),
        ("anthropic", "gemini", true, vec![]),
        ("anthropic", "openai", true, vec![openai()]),
        ("openai", "gemini", false, vec![openai()]),
        ("openai", "openai", true, vec![openai()]),
        ("deepseek", "gemini", false, vec![deepseek()]),
        ("deepseek", "gemini", true, vec![deepseek()]),
        ("deepseek", "openai", true, vec![openai(), deepseek()]),
    ];
    for (provider, image_provider, draw, expected) in cases {
        let responder = Responder::start(204).await;
        let config = config(provider, image_provider, draw);
        assert_eq!(
            check(&config, &responder).await,
            Ok(()),
            "{provider} image={image_provider} draw={draw}"
        );
        assert_eq!(
            responder.seen(),
            expected,
            "{provider} image={image_provider} draw={draw}"
        );
    }
}

#[tokio::test]
async fn http_failures_neither_follow_redirects_nor_disclose_secrets() {
    let config = config("openai", "gemini", false);
    for status in [200, 204, 299, 300, 302, 307, 401, 403, 429, 500] {
        let responder = Responder::start(status).await;
        let outcome = check(&config, &responder).await;
        assert_eq!(responder.seen().len(), 1, "status {status}");
        let Err(error) = outcome else {
            assert!((200..300).contains(&status), "status {status} accepted");
            continue;
        };
        assert_eq!(
            error,
            format!("OpenAI authenticated readiness probe failed: HTTP {status}")
        );
        let line = report::render(
            time::OffsetDateTime::UNIX_EPOCH,
            report::PROVIDER_CHECK_FAILED,
            &error,
        );
        for secret in [OPENAI_KEY, PRIVATE_BODY, REDIRECT_SECRET] {
            assert!(!line.contains(secret), "{line}");
        }
    }
}

#[tokio::test]
async fn unreachable_provider_is_not_ready() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let (openai, deepseek) = (
        format!("http://{address}/v1"),
        format!("http://{address}/v1"),
    );
    let endpoints = Endpoints {
        openai: &openai,
        deepseek: &deepseek,
    };
    let config = config("deepseek", "gemini", false);
    let client = providers::client().expect("readiness client");
    let error = providers::check(&config, &client, &endpoints, None)
        .await
        .expect_err("closed port is not ready");
    assert_eq!(error, "DeepSeek authenticated readiness probe failed");
}

fn vertex_fixture(credentials: Option<&str>) -> Fixture {
    assert!(PROFILE.contains(DRAW_ENABLED));
    let mut fixture = Fixture::new();
    let profile = fixture.file(
        "vertex-profile.json",
        &PROFILE.replace(DRAW_ENABLED, DRAW_DISABLED),
    );
    fixture
        .set(workercontract::PROFILE_FILE_ENV, &profile)
        .set("CHAT_PROVIDER", "vertex")
        .set("GOOGLE_CLOUD_PROJECT", "readiness-project")
        .set("GOOGLE_CLOUD_LOCATION", "global");
    if let Some(content) = credentials {
        let path = fixture.file("adc.json", content);
        fixture.set("GOOGLE_APPLICATION_CREDENTIALS", &path);
    }
    fixture
}

#[tokio::test]
async fn vertex_readiness_reads_the_credentials_the_bot_serves_with() {
    let usable = r#"{"type":"authorized_user","client_id":"id","client_secret":"secret-canary","refresh_token":"token-canary"}"#;
    let cases = [
        (Some(usable), 0, None),
        (
            Some(r#"{"type":"external_account","audience":"secret-canary"}"#),
            1,
            Some("vertex ai credentials must be a service account or an authorized user"),
        ),
        (None, 1, Some("GOOGLE_APPLICATION_CREDENTIALS is required")),
    ];
    for (credentials, code, error) in cases {
        let fixture = vertex_fixture(credentials);
        let outcome = command(fixture.env(), &["chat-bot", "--check-ai-providers"]).await;
        assert_eq!(outcome.code, code, "{credentials:?}: {}", outcome.stderr);
        if let Some(error) = error {
            assert!(outcome.stderr.contains(error), "{}", outcome.stderr);
        }
        assert!(
            !outcome.stderr.contains("secret-canary"),
            "{}",
            outcome.stderr
        );
        assert!(
            !outcome.stderr.contains("token-canary"),
            "{}",
            outcome.stderr
        );
    }
}
