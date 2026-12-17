use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chatbot_admin::{
    Authorizer, HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID, MAX_BODY_BYTES, Role, RuntimeSummary,
    SessionTargets, Target, TargetError,
};
use chatbot_state::session::Session;
use http::{Method, Request, StatusCode, header};

use super::super::Admin;
use super::support::{Harness, Reply, get, h3_client, send};

const ADMIN_TOKEN: &str = "console-gate";
const VIEWER: &str = "viewer-1";
const OPERATOR: &str = "operator-1";

struct NoSessions;

impl SessionTargets for NoSessions {
    fn load_session_target(
        &self,
        _target: &Target,
    ) -> impl Future<Output = Result<Option<Session>, TargetError>> + Send {
        ready(Ok(None))
    }

    fn reset_session_target(
        &self,
        _target: &Target,
        _event: chatbot_admin::audit::Event,
    ) -> impl Future<Output = Result<(), TargetError>> + Send {
        ready(Ok(()))
    }
}

fn admin() -> Admin {
    let users = [
        (VIEWER.to_owned(), Role::Viewer),
        (OPERATOR.to_owned(), Role::Operator),
    ];
    let authorizer = Arc::new(Authorizer::new(ADMIN_TOKEN, users, None));
    Admin::new(authorizer, RuntimeSummary::default(), NoSessions)
}

struct Console {
    harness: Harness,
    client: iris_h3::Client,
    address: std::net::SocketAddr,
}

impl Console {
    async fn start(withheld: bool, mounted: bool) -> Self {
        let harness = Harness::start_with(
            |settings| settings.ready_runtime_withheld = withheld,
            |parts| parts.admin = mounted.then(admin),
        )
        .await;
        let addresses = harness.app.listen().await.expect("listen");
        let client = h3_client(&harness.identity, addresses.h3);
        Self {
            harness,
            client,
            address: addresses.h3,
        }
    }

    async fn get(&self, path: &str, user: Option<&str>) -> Reply {
        let headers: Vec<(&str, &str)> = user.map_or_else(Vec::new, |user| {
            vec![
                (HEADER_ADMIN_TOKEN, ADMIN_TOKEN),
                (HEADER_ADMIN_USER_ID, user),
            ]
        });
        send(&self.client, get(self.address, path, &headers)).await
    }

    async fn reset(&self, body: Vec<u8>) -> Reply {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "https://localhost:{}/admin/sessions/reset",
                self.address.port()
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .header(HEADER_ADMIN_TOKEN, ADMIN_TOKEN)
            .header(HEADER_ADMIN_USER_ID, OPERATOR)
            .body(body)
            .expect("reset request");
        send(&self.client, request).await
    }

    async fn close(self) {
        self.client.close().await;
        let app = &self.harness.app;
        app.close(app.close_deadline()).await.expect("close app");
    }
}

fn json(reply: &Reply) -> serde_json::Value {
    serde_json::from_slice(&reply.body).expect("json body")
}

#[tokio::test]
async fn admin_tree_is_mounted_behind_the_authorizer() {
    let console = Console::start(false, true).await;
    let bare = console.get("/admin", None).await;
    assert_eq!(bare.status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(bare.header("location"), Some("/admin/"));
    let anonymous = console.get("/admin/status", None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let status = console.get("/admin/status", Some(VIEWER)).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.text());
    assert_eq!(json(&status)["status"], "ready");
    let escaped = console.get("/admin/%73tatus", Some(VIEWER)).await;
    assert_eq!(escaped.status, StatusCode::OK, "{}", escaped.text());
    for missing in ["/Admin", "/admin%2F"] {
        let reply = console.get(missing, Some(VIEWER)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(reply.text(), "404 page not found\n", "{missing}");
    }
    let undecodable = console.get("/admin/%ff", Some(VIEWER)).await;
    assert_eq!(
        undecodable.status,
        StatusCode::NOT_FOUND,
        "{}",
        undecodable.text()
    );
    console.close().await;
}

#[tokio::test]
async fn admin_metrics_require_a_viewer_even_when_escaped() {
    let console = Console::start(false, true).await;
    for path in ["/admin/metrics", "/admin/%6detrics"] {
        let anonymous = console.get(path, None).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED, "{path}");
        let viewer = console.get(path, Some(VIEWER)).await;
        assert_eq!(viewer.status, StatusCode::OK, "{path}");
        assert!(viewer.text().contains("chat_bot_webhook_requests_total"));
    }
    console.close().await;
}

#[tokio::test]
async fn withheld_runtime_readiness_needs_a_viewer_and_reports_failures() {
    let console = Console::start(true, true).await;
    let anonymous = console.get("/ready/runtime", None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let viewer = console.get("/ready/runtime", Some(VIEWER)).await;
    assert_eq!(viewer.status, StatusCode::OK, "{}", viewer.text());
    let body = json(&viewer);
    assert_eq!(body["status"], "ready");
    assert_eq!(body["dependencies"]["stateDB"], true);
    assert!(body["runtime"].is_object());
    console.close().await;
    let failing = Console::start(true, true).await;
    failing
        .harness
        .clients
        .iris
        .failing
        .store(true, Ordering::SeqCst);
    let degraded = failing.get("/ready/runtime", Some(VIEWER)).await;
    assert_eq!(degraded.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json(&degraded)["dependencies"]["iris"], false);
    failing.close().await;
}

#[tokio::test]
async fn admin_post_bodies_are_capped_at_the_console_limit() {
    let console = Console::start(false, true).await;
    let at_limit = console.reset(vec![b' '; MAX_BODY_BYTES]).await;
    assert_eq!(
        at_limit.status,
        StatusCode::BAD_REQUEST,
        "{}",
        at_limit.text()
    );
    let over = console.reset(vec![b' '; MAX_BODY_BYTES + 1]).await;
    assert_eq!(
        over.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        over.text()
    );
    console.close().await;
}

#[tokio::test]
async fn admin_routes_are_absent_without_a_console() {
    let console = Console::start(true, false).await;
    for path in [
        "/admin/status",
        "/admin/metrics",
        "/ready/runtime",
        "/admin",
    ] {
        let reply = console.get(path, Some(VIEWER)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    console.close().await;
}
