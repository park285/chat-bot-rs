use std::os::unix::fs::PermissionsExt;

use chatbot_state::testsupport::valkey;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::super::Production;
use super::support::{Fixture, Outcome, run};
use crate::app::tests::cert;

async fn invoke(fixture: &Fixture, args: &[&str]) -> Outcome {
    let mut full = Vec::with_capacity(args.len() + 1);
    full.push("chat-bot");
    full.extend_from_slice(args);
    run(fixture.env(), &full, Production, CancellationToken::new()).await
}

fn error_field(stderr: &str) -> String {
    let value: Value = serde_json::from_str(stderr.trim()).expect("json log line");
    assert_eq!(value["level"], "ERROR");
    value["error"].as_str().expect("error field").to_owned()
}

struct RejectCase {
    name: &'static str,
    unset: &'static [&'static str],
    set: &'static [(&'static str, &'static str)],
    needle: &'static str,
}

const REJECT_CASES: &[RejectCase] = &[
    RejectCase {
        name: "missing STATE_DB_PATH",
        unset: &["STATE_DB_PATH"],
        set: &[],
        needle: "STATE_DB_PATH is required",
    },
    RejectCase {
        name: "missing IRIS_BOT_TOKEN",
        unset: &["IRIS_BOT_TOKEN"],
        set: &[],
        needle: "IRIS_BOT_TOKEN",
    },
    RejectCase {
        name: "missing multiple",
        unset: &["STATE_DB_PATH", "IRIS_BOT_TOKEN"],
        set: &[],
        needle: "STATE_DB_PATH",
    },
    RejectCase {
        name: "invalid IRIS_TRANSPORT",
        unset: &[],
        set: &[("IRIS_TRANSPORT", "tcp")],
        needle: "IRIS_TRANSPORT",
    },
    RejectCase {
        name: "invalid IMAGE_QUOTA_DAILY",
        unset: &[],
        set: &[("IMAGE_QUOTA_DAILY", "abc")],
        needle: "IMAGE_QUOTA_DAILY",
    },
    RejectCase {
        name: "zero quota with draw",
        unset: &[],
        set: &[("IMAGE_QUOTA_DAILY", "0")],
        needle: "IMAGE_QUOTA_DAILY",
    },
    RejectCase {
        name: "invalid VALKEY_URL",
        unset: &[],
        set: &[("VALKEY_URL", "http://bad")],
        needle: "invalid valkey connection configuration",
    },
    RejectCase {
        name: "invalid duration",
        unset: &[],
        set: &[("READY_TIMEOUT", "bogus")],
        needle: "READY_TIMEOUT",
    },
    RejectCase {
        name: "missing profile file",
        unset: &[],
        set: &[("STACK_WORKER_PROFILE_FILE", "/nonexistent/profile.json")],
        needle: "profile_file_missing",
    },
];

#[tokio::test]
async fn startup_rejects_missing_or_invalid_configuration() {
    for case in REJECT_CASES {
        let mut fixture = Fixture::new();
        for key in case.unset {
            fixture.vars.remove(*key);
        }
        for &(key, value) in case.set {
            fixture.set(key, value);
        }
        let outcome = invoke(&fixture, &[]).await;
        assert_eq!(outcome.code, 1, "{}: {}", case.name, outcome.stderr);
        let error = error_field(&outcome.stderr);
        assert!(error.contains(case.needle), "{}: {error}", case.name);
    }
}

#[tokio::test]
async fn startup_handles_worker_profile_provider_checks_and_cli_rejections() {
    let fixture = Fixture::new();
    for flag in ["--check-worker-profile", "-check-worker-profile"] {
        let outcome = invoke(&fixture, &[flag]).await;
        assert_eq!(outcome.code, 0, "{flag}: {}", outcome.stderr);
        let summary: Value = serde_json::from_str(&outcome.stdout).expect("summary json");
        assert_eq!(summary["service"], "chatbotrs");
        assert_eq!(summary["role"], "bot");
    }

    let mut no_key = Fixture::new();
    no_key.vars.remove("OPENAI_API_KEY");
    let providers = invoke(&no_key, &["--check-ai-providers"]).await;
    assert_eq!(providers.code, 1, "{}", providers.stderr);

    for bad_args in [
        &["--check-worker-profile", "--fresh-install"][..],
        &["--nope"][..],
        &["serve"][..],
        &["resolve-webhook-inbox-dead"][..],
        &["resolve-webhook-inbox-dead", "-ids=x", "-operator=c1"][..],
    ] {
        let outcome = invoke(&fixture, bad_args).await;
        assert_eq!(outcome.code, 2, "{bad_args:?}: {}", outcome.stderr);
    }

    let probe = invoke(&fixture, &["probe-ready-runtime"]).await;
    assert_eq!(probe.code, 1, "{}", probe.stderr);
    assert!(
        probe.stderr.contains("HEALTHCHECK_CA_CERT_FILE"),
        "{}",
        probe.stderr
    );
}

fn configure_serve_tls(fixture: &mut Fixture, address: &str) {
    let identity = cert::localhost(fixture.directory.path());
    fixture.set("VALKEY_URL", &format!("redis://{address}/0"));
    fixture.set("IRIS_BASE_URL", "https://127.0.0.1:9");
    fixture.set("IRIS_H3_CA_FILE", identity.ca_file.to_str().expect("utf-8"));
    fixture.set(
        "CHATBOTRS_H3_CERT_FILE",
        identity.cert_file.to_str().expect("utf-8"),
    );
    fixture.set(
        "CHATBOTRS_H3_KEY_FILE",
        identity.key_file.to_str().expect("utf-8"),
    );
}

#[tokio::test]
async fn startup_fresh_install_checks() {
    let fixture = Fixture::new();
    let first = invoke(&fixture, &["--fresh-install"]).await;
    assert_eq!(first.code, 0, "{}", first.stderr);
    let second = invoke(&fixture, &["--fresh-install"]).await;
    assert_eq!(second.code, 1, "{}", second.stderr);
    assert!(
        error_field(&second.stderr).contains("record fresh state origin"),
        "{}",
        second.stderr
    );

    let mut bad = Fixture::new();
    bad.vars.remove("IRIS_WEBHOOK_TOKEN");
    let rejected = invoke(&bad, &["--fresh-install"]).await;
    assert_eq!(rejected.code, 1, "{}", rejected.stderr);
    assert!(
        rejected
            .stderr
            .contains("fresh install configuration rejected"),
        "{}",
        rejected.stderr
    );
}

#[tokio::test]
async fn startup_serve_directory_and_schema_checks() {
    let Some(_) = valkey::connect().await else {
        return;
    };
    let address = std::env::var("TEST_VALKEY_ADDR").expect("valkey address");

    let mut wide_dir = Fixture::new();
    configure_serve_tls(&mut wide_dir, &address);
    wide_dir.init_messages().await;
    std::fs::set_permissions(
        wide_dir.directory.path().join("state"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("set 0755");
    let bad_mode = invoke(&wide_dir, &[]).await;
    assert_eq!(bad_mode.code, 1, "{}", bad_mode.stderr);
    assert!(bad_mode.stderr.contains("mode 755"), "{}", bad_mode.stderr);

    let mut empty_schema = Fixture::new();
    let empty = empty_schema.directory.path().join("empty");
    std::fs::create_dir(&empty).expect("create empty dir");
    configure_serve_tls(&mut empty_schema, &address);
    empty_schema.set("RESPONSE_SCHEMA_DIR", empty.to_str().expect("utf-8"));
    let seeded = invoke(&empty_schema, &["--fresh-install"]).await;
    assert_eq!(seeded.code, 0, "{}", seeded.stderr);
    let missing = invoke(&empty_schema, &[]).await;
    assert_eq!(missing.code, 1, "{}", missing.stderr);
    assert!(
        error_field(&missing.stderr).contains("open SQLite messages"),
        "{}",
        missing.stderr
    );
    empty_schema.init_messages().await;
    let schema_fail = invoke(&empty_schema, &[]).await;
    assert_eq!(schema_fail.code, 1, "{}", schema_fail.stderr);
    assert!(
        error_field(&schema_fail.stderr).contains("load bot schema"),
        "{}",
        schema_fail.stderr
    );
}
