use std::time::Duration;

use super::{Fixture, assert_contains, assert_lacks};

#[test]
fn reports_every_shared_problem_together() {
    let mut fixture = Fixture::new();
    for (key, value) in [
        ("LOG_FORMAT", "yaml"),
        ("LOG_MAX_SIZE_MB", "0"),
        ("LOG_MAX_BACKUPS", "0"),
        ("READY_CACHE_TTL", "0s"),
        ("READY_TIMEOUT", "0s"),
        ("HTTP_SHUTDOWN_TIMEOUT", "0s"),
        ("ADMIN_RATE_LIMIT", "0"),
        ("ADMIN_RATE_WINDOW", "0s"),
        ("ADMIN_AUDIT_MAX_ENTRIES", "0"),
        ("ADMIN_AUDIT_RETENTION", "0s"),
        ("ADMIN_USER_IDS", ""),
        ("ADMIN_USER_ROLES", ""),
        ("VALKEY_USERNAME", "bot"),
    ] {
        fixture.set(key, value);
    }
    let problems = fixture.unset("STATE_DB_PATH").problems();
    for wanted in [
        "LOG_FORMAT must be json",
        "LOG_MAX_SIZE_MB must be >= 1",
        "LOG_MAX_BACKUPS must be >= 1",
        "READY_CACHE_TTL must be > 0",
        "READY_TIMEOUT must be > 0",
        "HTTP_SHUTDOWN_TIMEOUT must be > 0",
        "ADMIN_RATE_LIMIT must be >= 1",
        "ADMIN_RATE_WINDOW must be > 0",
        "ADMIN_AUDIT_MAX_ENTRIES must be >= 1",
        "ADMIN_AUDIT_RETENTION must be > 0",
        "ADMIN_USER_IDS is required when ADMIN_ENABLED is true",
        "VALKEY_USERNAME and VALKEY_PASSWORD_FILE must be configured together",
        "STATE_DB_PATH is required",
    ] {
        assert_contains(&problems, wanted);
    }
}

#[test]
fn admin_token_strength_is_required_when_enabled() {
    let mut fixture = Fixture::new();
    let short = fixture.secret_file("short-token", "short", 0o600);
    let problems = fixture.set("ADMIN_TOKEN_FILE", &short).problems();
    assert_contains(
        &problems,
        "ADMIN_TOKEN must contain at least 32 bytes when ADMIN_ENABLED is true",
    );
    let missing = Fixture::new().unset("ADMIN_TOKEN_FILE").problems();
    assert_contains(
        &missing,
        "ADMIN_TOKEN is required when ADMIN_ENABLED is true",
    );
    Fixture::new()
        .set("ADMIN_ENABLED", "false")
        .unset("ADMIN_TOKEN_FILE")
        .config();
}

#[test]
fn valkey_endpoint_is_required() {
    let problems = Fixture::new().unset("VALKEY_URL").problems();
    assert_eq!(problems, ["VALKEY_URL is required"]);
}

#[test]
fn valkey_settings_borrow_the_config_and_redact_connection_details() {
    let mut fixture = Fixture::new();
    let password_file = fixture.secret_file("valkey", "test-password", 0o600);
    let config = fixture
        .set("VALKEY_URL", "rediss://cache.example:6380/2")
        .set("VALKEY_USERNAME", "bot")
        .set("VALKEY_PASSWORD_FILE", &password_file)
        .set("VALKEY_TLS_CA_FILE", "certs/ca.pem")
        .config();
    let settings = chatbot_platform::valkey::Settings::from(&config.valkey);
    assert_eq!(settings.url, "rediss://cache.example:6380/2");
    assert_eq!(settings.username, "bot");
    assert_eq!(settings.password, "test-password");
    assert_eq!(
        settings.tls_ca_file,
        Some(std::path::Path::new("certs/ca.pem"))
    );
    let debug = format!("{settings:?}");
    assert!(!debug.contains(settings.url));
    assert!(!debug.contains(settings.password));
}

#[test]
fn guard_escalation_is_validated_only_when_enabled() {
    Fixture::new()
        .set("GUARD_ESCALATION_THRESHOLD", "0")
        .config();
    let problems = Fixture::new()
        .set("GUARD_ESCALATION_ENABLED", "true")
        .set("GUARD_ESCALATION_THRESHOLD", "0")
        .set("GUARD_ESCALATION_BASE_MUTE", "10m")
        .set("GUARD_ESCALATION_MAX_MUTE", "5m")
        .problems();
    assert_contains(&problems, "GUARD_ESCALATION_THRESHOLD must be >= 1");
    assert_contains(
        &problems,
        "GUARD_ESCALATION_MAX_MUTE must be >= GUARD_ESCALATION_BASE_MUTE",
    );
}

#[test]
fn structured_output_assets_must_exist() {
    let problems = Fixture::new()
        .set("RESPONSE_SCHEMA_DIR", "/nonexistent/schemas")
        .set("UI_LABELS_PATH", "/nonexistent/ui.yml")
        .set("RESPONSE_RENDERER_PATH", env!("CARGO_MANIFEST_DIR"))
        .problems();
    assert_contains(
        &problems,
        "RESPONSE_SCHEMA_DIR must point to an existing directory",
    );
    assert_contains(&problems, "UI_LABELS_PATH must point to an existing file");
    assert_contains(
        &problems,
        "RESPONSE_RENDERER_PATH must point to an existing file",
    );
}

#[test]
fn an_uninspectable_asset_path_reports_the_cause() {
    let below_a_file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml/ui.yml");
    let problems = Fixture::new()
        .set("UI_LABELS_PATH", below_a_file)
        .problems();
    assert_contains(&problems, "UI_LABELS_PATH must point to an existing file: ");
}

#[test]
fn h3_listener_requires_certificate_and_key() {
    let problems = Fixture::new()
        .unset("CHATBOTRS_H3_CERT_FILE")
        .set("CHATBOTRS_H3_KEY_FILE", "   ")
        .problems();
    assert_contains(&problems, "CHATBOTRS_H3_CERT_FILE is required");
    assert_contains(&problems, "CHATBOTRS_H3_KEY_FILE is required");
    let config = Fixture::new()
        .set("CHATBOTRS_H3_CERT_FILE", "  /run/cert.pem  ")
        .config();
    assert_eq!(config.h3.cert_file.to_str(), Some("/run/cert.pem"));
}

#[test]
fn iris_base_url_must_be_a_plain_endpoint() {
    for base_url in [
        "https://",
        "https:///path",
        "https://user:secret@iris.example",
        "https://iris.example?target=other",
        "https://iris.example#fragment",
        "mailto:iris@example.com",
    ] {
        let problems = Fixture::new().set("IRIS_BASE_URL", base_url).problems();
        assert_eq!(
            problems,
            ["IRIS_BASE_URL must be a valid URL with a host"],
            "{base_url}"
        );
    }
    Fixture::new()
        .set("IRIS_BASE_URL", "https://iris.example/tenant/chatbot")
        .config();
    let missing = Fixture::new()
        .unset("IRIS_BASE_URL")
        .unset("IRIS_BOT_TOKEN")
        .problems();
    assert_contains(&missing, "IRIS_BASE_URL is required");
    assert_contains(&missing, "IRIS_BOT_TOKEN is required");
    let token = Fixture::new().unset("IRIS_WEBHOOK_TOKEN").problems();
    assert_eq!(token, ["IRIS_WEBHOOK_TOKEN is required"]);
}

#[test]
fn iris_transport_accepts_sdk_vocabulary_only() {
    for transport in ["h3", "HTTP1", " http1 "] {
        Fixture::new().set("IRIS_TRANSPORT", transport).config();
    }
    let problems = Fixture::new().set("IRIS_TRANSPORT", "grpc").problems();
    assert_eq!(problems, ["unsupported IRIS_TRANSPORT: grpc"]);
}

#[test]
fn session_and_stream_bounds() {
    let problems = Fixture::new()
        .set("SESSION_TTL", "999ms")
        .set("SESSION_APPEND_TIMEOUT", "0s")
        .set("SESSION_MAX_PINNED", "0")
        .set("HANGANG_API_TIMEOUT", "0s")
        .set("STREAM_NOTIFY_SECOND_DELAY", "12s")
        .problems();
    for wanted in [
        "SESSION_TTL must be >= 1s",
        "SESSION_APPEND_TIMEOUT must be > 0",
        "SESSION_MAX_PINNED must be >= 1",
        "HANGANG_API_TIMEOUT must be > 0",
        "STREAM_NOTIFY_SECOND_DELAY must be greater than STREAM_NOTIFY_FIRST_DELAY",
    ] {
        assert_contains(&problems, wanted);
    }
}

#[test]
fn ai_usage_retention_covers_inbox_horizon() {
    let problems = Fixture::new()
        .set("AI_USAGE_RETENTION_DAYS", "6")
        .set("QUESTION_STATUS_LOOKUP_TIMEOUT", "0s")
        .problems();
    assert_contains(
        &problems,
        "AI_USAGE_RETENTION_DAYS must be >= 7 to cover the durable inbox retry/idempotency horizon",
    );
    assert_contains(&problems, "QUESTION_STATUS_LOOKUP_TIMEOUT must be > 0");
}

#[test]
fn metrics_exposure_requires_strong_token_and_loopback() {
    let mut fixture = Fixture::new();
    let short = fixture.secret_file("short-metrics", "short", 0o600);
    let problems = fixture
        .set("CHATBOTRS_METRICS_AUTH_TOKEN_FILE", &short)
        .set("CHATBOTRS_METRICS_ADDR", "0.0.0.0:9090")
        .problems();
    assert_contains(&problems, "CHATBOTRS_METRICS_ADDR must bind to loopback");
    assert_contains(&problems, "when CHATBOTRS_METRICS_ADDR is set");
    assert_contains(&problems, "when METRICS_PUBLIC_ENABLED=true");
    for addr in [
        "127.0.0.1:9090",
        "[::1]:9090",
        "localhost:9090",
        "[::ffff:127.0.0.1]:9090",
    ] {
        Fixture::new().set("CHATBOTRS_METRICS_ADDR", addr).config();
    }
    Fixture::new()
        .set("CHATBOTRS_METRICS_ADDR", "0.0.0.0:9090")
        .set("CHATBOTRS_METRICS_ALLOW_NON_LOOPBACK", "true")
        .config();
    Fixture::new()
        .set("METRICS_ENABLED", "false")
        .unset("CHATBOTRS_METRICS_AUTH_TOKEN_FILE")
        .config();
}

#[test]
fn mention_inbox_overrides_must_be_canonical_ids() {
    let config = Fixture::new()
        .set(
            "MENTION_INBOX_DISABLED_ROOM_IDS",
            " 18219201472247343 ,9223372036854775807",
        )
        .set("MENTION_INBOX_DISABLED_USER_IDS", "18446744073709551615")
        .config();
    assert_eq!(config.mention_inbox.disabled_room_ids.len(), 2);
    for (key, value, wanted) in [
        (
            "MENTION_INBOX_DISABLED_ROOM_IDS",
            "1,,2",
            "must not contain blank or duplicate entries",
        ),
        (
            "MENTION_INBOX_DISABLED_USER_IDS",
            "7,7",
            "must not contain blank or duplicate entries",
        ),
        (
            "MENTION_INBOX_DISABLED_ROOM_IDS",
            "007",
            "must contain canonical positive decimal IDs",
        ),
        (
            "MENTION_INBOX_DISABLED_ROOM_IDS",
            "9223372036854775808",
            "must contain canonical positive decimal IDs",
        ),
        (
            "MENTION_INBOX_DISABLED_USER_IDS",
            "+5",
            "must contain canonical positive decimal IDs",
        ),
        (
            "MENTION_INBOX_DISABLED_USER_IDS",
            "0",
            "must contain canonical positive decimal IDs",
        ),
    ] {
        let problems = Fixture::new()
            .set("MENTION_INBOX_ENABLED", "false")
            .set(key, value)
            .problems();
        assert_contains(&problems, &format!("{key} {wanted}"));
    }
}

#[test]
fn mention_inbox_windows_and_pruning() {
    Fixture::new()
        .set("MENTION_INBOX_RECENT_WINDOW", "0s")
        .config();
    Fixture::new()
        .set("MENTION_INBOX_ENABLED", "false")
        .set("MENTION_INBOX_RECENT_WINDOW", "-1s")
        .config();
    let problems = Fixture::new()
        .set("MENTION_INBOX_RECENT_WINDOW", "-1s")
        .set("MENTION_INBOX_PRUNE_BATCH_SIZE", "10001")
        .set("MENTION_INBOX_PRUNE_INTERVAL", "0s")
        .problems();
    assert_contains(
        &problems,
        "MENTION_INBOX_RECENT_WINDOW must be >= 0 when mention inbox is enabled",
    );
    assert_contains(
        &problems,
        "MENTION_INBOX_PRUNE_BATCH_SIZE must be between 1 and 10000",
    );
    assert_contains(&problems, "MENTION_INBOX_PRUNE_INTERVAL must be > 0");
    let short = Fixture::new()
        .set("MENTION_INBOX_RETENTION", "5m")
        .problems();
    assert_eq!(
        short,
        [
            "MENTION_INBOX_RETENTION must be at least MENTION_INBOX_RECENT_WINDOW when mention inbox is enabled"
        ]
    );
}

#[test]
fn command_budget_tracks_stream_timeout() {
    let problems = Fixture::new().set("AI_STREAM_TIMEOUT", "10m").problems();
    assert_contains(
        &problems,
        "command.ask_timeout_ms must be >= AI_STREAM_TIMEOUT + command.cleanup_timeout_ms; actual=255000 required=615000",
    );
    let vision = Fixture::new()
        .set("IMAGE_VISION_TIMEOUT", "100s")
        .problems();
    assert_contains(
        &vision,
        "command.image_timeout_ms must be >= cumulative_image_download_budget",
    );
    assert_lacks(&vision, "ask_timeout_ms");
}

#[test]
fn llm_attempt_policy_defaults_switches_and_bounds() {
    let config = Fixture::new().config();
    let policy = config.ai.attempt_policy().unwrap();
    assert_eq!(policy.header_timeout, config.ai.response_header_timeout);
    assert_eq!(policy.max_attempts.get(), 3);
    assert_eq!(policy.hedge_after, None);
    let opted_in = Fixture::new().set("AI_HEDGE_AFTER", "20s").config();
    assert_eq!(
        opted_in.ai.attempt_policy().unwrap().hedge_after,
        Some(Duration::from_secs(20))
    );
    let single = Fixture::new()
        .set("AI_MAX_ATTEMPTS", "1")
        .set("AI_HEDGE_AFTER", "0s")
        .config()
        .ai
        .attempt_policy()
        .unwrap();
    assert_eq!((single.max_attempts.get(), single.hedge_after), (1, None));
    for attempts in ["0", "6"] {
        assert_contains(
            &Fixture::new().set("AI_MAX_ATTEMPTS", attempts).problems(),
            "AI_MAX_ATTEMPTS must be between 1 and 5",
        );
    }
    assert_contains(
        &Fixture::new().set("AI_HEDGE_AFTER", "-1s").failures(),
        "AI_HEDGE_AFTER must be >= 0",
    );
}
