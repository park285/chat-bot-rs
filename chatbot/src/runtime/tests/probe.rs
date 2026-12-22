use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chatbot_admin::{Authorizer, Role, SessionTargets, Target as AdminTarget, TargetError};
use chatbot_provider::config::{Config, Secret};
use chatbot_session::Session;
use http::StatusCode;
use http_body_util::Full;
use tokio_util::bytes::Bytes;

use super::super::probe::{
    AdminHeaders, BODY_LIMIT, Dependencies, Report, Target, Trust, WorkerProfile, fetch, read_body,
};
use super::support::Fixture;
use crate::app::Admin;
use crate::app::tests::support::Harness;

const ADMIN_TOKEN: &str = "probe-admin-token-for-ready-runtime";

fn admin_config(addr: &str) -> Config {
    let mut fixture = Fixture::new();
    let token = fixture.file("admin-token", &format!(" {ADMIN_TOKEN} "));
    fixture
        .set("ADMIN_ENABLED", "true")
        .set("ADMIN_TOKEN_FILE", &token)
        .set("ADMIN_USER_IDS", "user-b,user-a");
    let mut config = fixture.load().unwrap_or_else(|error| panic!("{error:?}"));
    config.h3.addr = addr.to_owned();
    config
}

fn target(host: &str, admin: bool, config: &Config) -> Target {
    Target {
        host: host.to_owned(),
        port: 31001,
        admin: admin.then(|| AdminHeaders {
            token: Secret::new(ADMIN_TOKEN.to_owned()),
            user: "user-a".to_owned(),
        }),
        timeout: config.ready.timeout + Duration::from_secs(2),
    }
}

#[test]
fn listener_address_and_admin_identity_select_the_probe_target() {
    for (addr, host) in [
        (":31001", "127.0.0.1"),
        ("[::]:31001", "127.0.0.1"),
        ("0.0.0.0:31001", "127.0.0.1"),
        ("100.64.0.1:31001", "100.64.0.1"),
    ] {
        let config = admin_config(addr);
        assert_eq!(
            Target::from_config(&config),
            Ok(target(host, true, &config)),
            "{addr}"
        );
    }
    let mut public = admin_config(":31001");
    public.admin.enabled = false;
    assert_eq!(
        Target::from_config(&public),
        Ok(target("127.0.0.1", false, &public))
    );
}

#[test]
fn unreadable_admin_identity_and_malformed_listener_are_rejected() {
    let mut unreadable = admin_config(":31001");
    unreadable.admin.user_ids.clear();
    unreadable.admin.user_roles.clear();
    let error = Target::from_config(&unreadable).expect_err("no viewer");
    assert!(
        error.contains("no configured admin user may read /ready/runtime"),
        "{error}"
    );
    let error = Target::from_config(&admin_config("31001")).expect_err("no port");
    assert!(error.contains("CHATBOTRS"), "{error}");
}

#[tokio::test]
async fn response_body_is_capped_at_the_limit() {
    let limit = usize::try_from(BODY_LIMIT).expect("limit fits usize");
    let full = Bytes::from(vec![b'a'; limit]);
    assert_eq!(read_body(Full::new(full.clone())).await, Ok(full));
    assert_eq!(
        read_body(Full::new(Bytes::from(vec![b'a'; limit + 1]))).await,
        Err("response body exceeds 65536 bytes".to_owned())
    );
}

struct NoSessions;

impl SessionTargets for NoSessions {
    fn load_session_target(
        &self,
        _target: &AdminTarget,
    ) -> impl Future<Output = Result<Option<Session>, TargetError>> + Send {
        ready(Ok(None))
    }

    fn reset_session_target(
        &self,
        _target: &AdminTarget,
        _event: chatbot_admin::audit::Event,
    ) -> impl Future<Output = Result<(), TargetError>> + Send {
        ready(Ok(()))
    }
}

fn mount(config: &Config) -> Admin {
    let users = [("user-a".to_owned(), Role::Viewer)];
    let authorizer = Arc::new(Authorizer::new(ADMIN_TOKEN, users, None));
    Admin::new(authorizer, super::super::admin::summary(config), NoSessions)
}

async fn probe(failing_valkey: bool, admin: bool) -> Report {
    let config = admin_config(":31001");
    let harness = Harness::start_with(
        |settings| settings.ready_runtime_withheld = admin,
        |parts| parts.admin = admin.then(|| mount(&config)),
    )
    .await;
    harness
        .clients
        .valkey
        .failing
        .store(failing_valkey, Ordering::SeqCst);
    let addresses = harness.app.listen().await.expect("listen");
    let target = Target {
        host: addresses.h3.ip().to_string(),
        port: addresses.h3.port(),
        ..target("127.0.0.1", admin, &config)
    };
    let trust = Trust {
        ca_file: harness.identity.ca_file.to_string_lossy().into_owned(),
        server_name: "localhost".to_owned(),
    };
    let report = fetch(&target, &trust).await.expect("probe ready runtime");
    harness
        .app
        .close(harness.app.close_deadline())
        .await
        .expect("close app");
    report
}

const HEALTHY: Dependencies = Dependencies {
    valkey: true,
    state_db: true,
    iris: true,
};

#[tokio::test]
async fn probe_reads_the_admin_ready_runtime_over_http3() {
    let ready = probe(false, true).await;
    assert_eq!(
        (
            ready.http_status,
            ready.status.as_str(),
            ready.dependencies,
            ready.ready()
        ),
        (200, "ready", Some(HEALTHY), true)
    );
    let profile = ready.stack_worker_profile.expect("worker profile");
    assert_eq!(
        (profile.contract_version, profile.profile_id.as_str()),
        (1, "chatbotrs-test")
    );
}

#[tokio::test]
async fn probe_reports_a_degraded_public_runtime() {
    let degraded = probe(true, false).await;
    assert_eq!(
        (
            degraded.http_status,
            degraded.status.as_str(),
            degraded.ready()
        ),
        (StatusCode::SERVICE_UNAVAILABLE.as_u16(), "degraded", false)
    );
    assert_eq!(degraded.dependencies, None);
    assert_eq!(degraded.stack_worker_profile, None::<WorkerProfile>);
}

#[tokio::test]
async fn probe_requires_a_trust_anchor() {
    let config = admin_config(":31001");
    let trust = Trust {
        ca_file: String::new(),
        server_name: String::new(),
    };
    let error = fetch(&target("127.0.0.1", false, &config), &trust)
        .await
        .expect_err("no CA");
    assert_eq!(
        error,
        "create HTTP/3 client: HEALTHCHECK_CA_CERT_FILE is required"
    );
}

#[test]
fn target_debug_never_exposes_admin_token() {
    let config = admin_config(":31001");
    let parsed = Target::from_config(&config).expect("valid probe target");
    let rendered = format!("{parsed:?}");
    assert!(!rendered.contains(ADMIN_TOKEN), "{rendered}");
    assert!(rendered.contains("Secret(redacted)"), "{rendered}");
}
