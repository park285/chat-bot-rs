use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::support::{Outcome, bash, combined, quote_path, script, temp_dir, write_file};

pub fn env_lib(body: &str) -> Outcome {
    let lib = quote_path(&script("scripts/lib/chatbotrs-runtime-env.sh"));
    combined(bash(&format!("set -euo pipefail; source {lib}; {body}")))
}

pub fn secret(dir: &Path, name: &str, content: &str, mode: u32) -> PathBuf {
    let path = dir.join(name);
    write_file(&path, content, mode);
    path
}

pub fn env_file(dir: &Path, name: &str, content: &str) -> PathBuf {
    secret(dir, name, content, 0o600)
}

fn fixture(dir: &Path, values: &[(&str, &str)]) -> PathBuf {
    let content = values
        .iter()
        .fold(String::new(), |mut content, (key, value)| {
            let _ = writeln!(content, "{key}={value}");
            content
        });
    env_file(dir, "runtime.env", &content)
}

#[test]
fn accepts_valid_fixture() {
    let dir = temp_dir();
    let valid = quote_path(&fixture(
        dir.path(),
        &[
            ("IRIS_BASE_URL", "https://iris.example.test"),
            ("IRIS_BOT_TOKEN", "botfixture"),
            ("IRIS_WEBHOOK_TOKEN", "webhookfixture"),
            ("SERVER_PORT", "31001"),
        ],
    ));
    let outcome = env_lib(&format!(
        "validate_rendered_env_file {valid} IRIS_BASE_URL IRIS_BOT_TOKEN IRIS_WEBHOOK_TOKEN SERVER_PORT"
    ));
    assert!(outcome.ok(), "{}", outcome.output);
}

#[test]
fn rejects_invalid_fixtures_without_leaking() {
    let cases = [
        (
            "IRIS_BASE_URL=https://iris.example.test\nIRIS_BOT_TOKEN=botfixture\n",
            "IRIS_BASE_URL IRIS_BOT_TOKEN IRIS_WEBHOOK_TOKEN",
        ),
        (
            "IRIS_BASE_URL=https://iris.example.test\nbad key=value\nIRIS_WEBHOOK_TOKEN=webhookfixture\n",
            "IRIS_BASE_URL IRIS_WEBHOOK_TOKEN",
        ),
    ];
    for (content, required) in cases {
        let dir = temp_dir();
        let path = quote_path(&env_file(dir.path(), "runtime.env", content));
        let outcome = env_lib(&format!("validate_rendered_env_file {path} {required}"));
        assert!(!outcome.ok(), "{required}: {}", outcome.output);
        for value in ["botfixture", "webhookfixture"] {
            assert!(
                !outcome.contains(value),
                "leaked {value}: {}",
                outcome.output
            );
        }
    }
}

fn effective_addr(common: &str, bot: &str) -> String {
    let dir = temp_dir();
    let common = env_file(dir.path(), "common.env", common);
    let bot = env_file(dir.path(), "bot.env", bot);
    let outcome = env_lib(&format!(
        "read_env_assignment_from_files CHATBOTRS_H3_ADDR {} {}",
        quote_path(&common),
        quote_path(&bot)
    ));
    assert!(outcome.ok(), "{}", outcome.output);
    outcome.output.trim().to_owned()
}

#[test]
fn later_file_without_key_keeps_earlier_value() {
    assert_eq!(
        effective_addr("CHATBOTRS_H3_ADDR=:9999\n", "SERVER_PORT=31001\n"),
        ":9999"
    );
}

#[test]
fn later_file_overrides_earlier_value() {
    assert_eq!(
        effective_addr("CHATBOTRS_H3_ADDR=:9999\n", "CHATBOTRS_H3_ADDR=:31001\n"),
        ":31001"
    );
}

#[test]
fn preflight_maps_container_cert_paths_to_host_mount() {
    let dir = temp_dir();
    let certs = dir.path().join("host-certs");
    let token = secret(&certs, "metrics-auth-token", "metrics-token-fixture", 0o600);
    secret(&certs, "chatbotrs-h3.crt", "cert-pem-fixture", 0o644);
    secret(&certs, "chatbotrs-h3.key", "key-pem-fixture", 0o600);
    secret(&certs, "iris-ca.pem", "ca-pem-fixture", 0o644);
    let common = env_file(
        dir.path(),
        "common.env",
        &format!("CHATBOTRS_METRICS_AUTH_TOKEN_FILE={}\n", token.display()),
    );
    let bot = env_file(
        dir.path(),
        "bot.env",
        "CHATBOTRS_H3_CERT_FILE=/run/chatbotrs/certs/chatbotrs-h3.crt\nCHATBOTRS_H3_KEY_FILE=/run/chatbotrs/certs/chatbotrs-h3.key\n",
    );
    let outcome = env_lib(&format!(
        "CHATBOTRS_HOST_CERTS_DIR={} CHATBOTRS_METRICS_AUTH_TOKEN_FILE= require_runtime_secret_files {} {}",
        quote_path(&certs),
        quote_path(&common),
        quote_path(&bot)
    ));
    assert!(outcome.ok(), "{}", outcome.output);
}
