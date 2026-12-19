mod providers;
mod validation;
mod workers;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use envutil::Env;
use logging::LogLevel;
use tempfile::TempDir;
use workercontract::PROFILE_FILE_ENV;

use super::{AdminRole, Config, Error, ImageProvider, WebSearch};

const PROFILE: &str = include_str!("testdata/stack-worker-profile.json");
const ADMIN_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ROOM_USER: &str = "18219201472247343/5011091868391606111";

pub struct Fixture {
    vars: BTreeMap<String, String>,
    profile: String,
    directory: TempDir,
}

fn configs(path: &str) -> String {
    format!("{}/../../configs/{path}", env!("CARGO_MANIFEST_DIR"))
}

const FIXED_VARS: [(&str, &str); 52] = [
    ("LOG_LEVEL", "warn"),
    ("LOG_DIR", "test-logs"),
    ("LOG_FILE", "test.log"),
    ("METRICS_ENABLED", "true"),
    ("METRICS_PUBLIC_ENABLED", "true"),
    ("READY_CACHE_TTL", "1500ms"),
    ("ADMIN_ENABLED", "true"),
    ("ADMIN_USER_IDS", "admin-1,admin-2"),
    ("ADMIN_USER_ROLES", "admin-1:viewer,admin-2:operator"),
    ("ADMIN_ROOM_IDS", "room-admin-1,room-admin-2"),
    ("BANNED_USER_IDS", "banned-1,banned-2"),
    ("ADMIN_RATE_LIMIT", "15"),
    ("ADMIN_RATE_WINDOW", "2m"),
    ("ADMIN_AUDIT_MAX_ENTRIES", "250"),
    ("ADMIN_AUDIT_RETENTION", "168h"),
    ("IRIS_BASE_URL", "https://iris.example"),
    ("IRIS_TRANSPORT", "h3"),
    (
        "CHATBOTRS_H3_CERT_FILE",
        "/run/chatbotrs/certs/chatbotrs-h3.crt",
    ),
    (
        "CHATBOTRS_H3_KEY_FILE",
        "/run/chatbotrs/certs/chatbotrs-h3.key",
    ),
    ("IRIS_WEBHOOK_TOKEN", "test-webhook-token"),
    ("IRIS_BOT_TOKEN", "test-bot-token"),
    ("IRIS_HTTP_TIMEOUT_SECONDS", "11"),
    ("IMAGE_QUOTA_DAILY", "9"),
    ("IMAGE_QUOTA_EXEMPT_ROOM_IDS", "room-1,room-2"),
    ("IMAGE_QUOTA_EXEMPT_USER_IDS", "user-1,user-2"),
    ("OPENAI_API_KEY", "proxy-key"),
    ("GEMINI_API_KEY", "gemini-fixture-key"),
    ("AI_MAX_IDLE_CONNS", "40"),
    ("AI_MAX_IDLE_CONNS_PER_HOST", "18"),
    ("AI_STREAM_TIMEOUT", "4m"),
    ("IMAGE_VISION_TIMEOUT", "35s"),
    ("IMAGE_VISION_MIN_BUDGET", "25s"),
    ("AI_DIAL_TIMEOUT", "4s"),
    ("AI_RESPONSE_HEADER_TIMEOUT", "6s"),
    ("AI_IDLE_CONN_TIMEOUT", "95s"),
    ("STREAM_NOTIFY_FIRST_DELAY", "12s"),
    ("STREAM_NOTIFY_SECOND_DELAY", "45s"),
    ("AI_BREAKER_INTERVAL", "45s"),
    ("AI_BREAKER_OPEN_TIMEOUT", "25s"),
    ("AI_BREAKER_FAILURE_COUNT", "7"),
    ("AI_BREAKER_HALF_OPEN_MAX_REQUESTS", "2"),
    ("VALKEY_URL", "redis://127.0.0.1:6379/1"),
    ("SESSION_TTL", "2h"),
    ("SESSION_MAX_COUNT", "40"),
    ("SESSION_MAX_PINNED", "8"),
    ("SESSION_MAX_LIST_SIZE", "15"),
    ("STATE_DB_PATH", "/var/lib/chatbotrs/state/chatbot.db"),
    ("MESSAGES_PATH", "messages.yml"),
    ("PROMPTS_PATH", "prompts.yml"),
    ("GUARD_RULEPACKS_DIR", "rules//packs/./"),
    ("GUARD_CACHE_SIZE", "123"),
    ("GUARD_CACHE_TTL", "30m"),
];

fn valid_vars() -> Vec<(&'static str, String)> {
    let mut vars: Vec<(&'static str, String)> = FIXED_VARS
        .into_iter()
        .map(|(key, value)| (key, value.to_owned()))
        .collect();
    vars.extend([
        ("RESPONSE_SCHEMA_DIR", configs("schemas")),
        ("UI_LABELS_PATH", configs("ui_labels.yml")),
        ("RESPONSE_RENDERER_PATH", configs("response_renderer.yml")),
        ("DESIGNATED_USER_NAMES", format!("{ROOM_USER}=고슴도치")),
        ("NICKNAME_HISTORY_DISPLAY_LIMITS", format!("{ROOM_USER}:5")),
    ]);
    vars
}

impl Fixture {
    pub fn new() -> Self {
        let mut fixture = Self {
            vars: valid_vars()
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            profile: PROFILE.to_owned(),
            directory: tempfile::tempdir().unwrap(),
        };
        let admin = fixture.secret_file("admin-token", ADMIN_TOKEN, 0o600);
        let metrics = fixture.secret_file("metrics-token", &"m".repeat(32), 0o600);
        fixture.set("ADMIN_TOKEN_FILE", &admin);
        fixture.set("CHATBOTRS_METRICS_AUTH_TOKEN_FILE", &metrics);
        fixture
    }

    pub fn set(&mut self, key: &str, value: &str) -> &mut Self {
        self.vars.insert(key.to_owned(), value.to_owned());
        self
    }

    pub fn unset(&mut self, key: &str) -> &mut Self {
        self.vars.remove(key);
        self
    }

    pub fn secret_file(&self, name: &str, content: &str, mode: u32) -> String {
        let path = self.directory.path().join(name);
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path.to_str().unwrap().to_owned()
    }

    pub fn edit_profile(&mut self, from: &str, to: &str) -> &mut Self {
        assert!(self.profile.contains(from), "profile lacks {from}");
        self.profile = self.profile.replacen(from, to, 1);
        self
    }

    pub fn disable_worker(&mut self, worker: &str) -> &mut Self {
        let start = self.profile.find(&format!("\"{worker}\": {{")).unwrap();
        let offset = start + self.profile[start..].find("\"enabled\": true").unwrap();
        self.profile
            .replace_range(offset..offset + 15, "\"enabled\": false");
        self
    }

    pub fn load(&self) -> Result<Config, Error> {
        let path = self.secret_file("profile.json", &self.profile, 0o600);
        let mut vars = self.vars.clone();
        vars.insert(PROFILE_FILE_ENV.to_owned(), path);
        let env = Env::from_pairs(vars);
        Config::load(&env, &Config::load_profile(&env)?)
    }

    pub fn config(&self) -> Config {
        self.load().unwrap_or_else(|error| panic!("{error}"))
    }

    pub fn problems(&self) -> Vec<String> {
        match self.load() {
            Err(Error::Invalid(problems)) => problems,
            other => panic!("want validation problems, got {other:?}"),
        }
    }

    pub fn failures(&self) -> Vec<String> {
        match self.load() {
            Err(Error::Load(failures)) => failures,
            other => panic!("want load failures, got {other:?}"),
        }
    }
}

pub fn assert_contains(messages: &[String], wanted: &str) {
    assert!(
        messages.iter().any(|message| message.contains(wanted)),
        "{messages:#?} lacks {wanted:?}"
    );
}

pub fn assert_lacks(messages: &[String], unwanted: &str) {
    assert!(
        !messages.iter().any(|message| message.contains(unwanted)),
        "{messages:#?} contains {unwanted:?}"
    );
}

#[test]
fn worker_profile_path_comes_from_the_env_snapshot() {
    assert_eq!(
        Config::load_profile(&Env::from_pairs(Vec::<(String, String)>::new())).map(drop),
        Err(Error::Load(vec![
            "load stack worker profile: workercontract: STACK_WORKER_PROFILE_FILE is required"
                .to_owned()
        ]))
    );
}

#[test]
fn loads_valid_environment() {
    let config = Fixture::new().config();
    assert_eq!(
        (
            config.log.level,
            config.log.dir.as_deref().and_then(Path::to_str),
            config.ready.cache_ttl
        ),
        (
            LogLevel::Warn,
            Some("test-logs"),
            Duration::from_millis(1_500)
        )
    );
    assert_eq!(config.admin.token.expose(), ADMIN_TOKEN);
    assert_eq!(
        config.admin.user_roles.get("admin-2"),
        Some(&AdminRole::Operator)
    );
    assert_eq!(
        (
            config.iris.client.timeout,
            config.image.quota.daily,
            config.session.ttl
        ),
        (Duration::from_secs(11), 9, Duration::from_hours(2))
    );
    assert_eq!(
        (
            config.ai.chat_model.as_str(),
            config.ai.breaker.map(|breaker| breaker.failure_count)
        ),
        (super::DEFAULT_CHAT_MODEL, Some(7))
    );
    assert_eq!(
        (
            config.guard.cache_size,
            config.guard.rulepacks_dir.as_deref()
        ),
        (123, Some(Path::new("rules/packs")))
    );
    assert_eq!(config.web_search, WebSearch::Native);
}

#[test]
fn loads_room_scoped_access_and_redacts_secrets() {
    let config = Fixture::new().config();
    let access = &config.access;
    assert_eq!(
        access
            .designated_user_names
            .get(ROOM_USER)
            .map(String::as_str),
        Some("고슴도치")
    );
    assert_eq!(
        access.nickname_history_display_limits.get(ROOM_USER),
        Some(&5)
    );
    let debug = format!("{config:?}");
    assert!(debug.contains("Secret(redacted)"), "{debug}");
    assert!(!debug.contains(ADMIN_TOKEN));
}

const OPTIONAL_KEYS: [&str; 15] = [
    "LOG_LEVEL",
    "LOG_DIR",
    "LOG_FILE",
    "READY_CACHE_TTL",
    "AI_STREAM_TIMEOUT",
    "IRIS_HTTP_TIMEOUT_SECONDS",
    "SESSION_TTL",
    "SESSION_MAX_COUNT",
    "SESSION_MAX_PINNED",
    "SESSION_MAX_LIST_SIZE",
    "GUARD_CACHE_SIZE",
    "GUARD_CACHE_TTL",
    "GUARD_RULEPACKS_DIR",
    "AI_MAX_IDLE_CONNS",
    "AI_MAX_IDLE_CONNS_PER_HOST",
];

fn defaults() -> Config {
    let mut fixture = Fixture::new();
    for key in OPTIONAL_KEYS {
        fixture.unset(key);
    }
    fixture.config()
}

#[test]
fn log_and_timeout_defaults_apply_when_unset() {
    let config = defaults();
    let log = &config.log;
    assert_eq!(
        (
            log.level,
            log.dir.as_deref().and_then(Path::to_str),
            log.file.as_str()
        ),
        (LogLevel::Info, Some("logs"), "bot.log")
    );
    assert_eq!(
        (
            log.max_size_mb,
            log.max_backups,
            log.max_age_days,
            log.compress
        ),
        (5, 5, 30, true)
    );
    assert_eq!(
        (config.ready.cache_ttl, config.ready.timeout),
        (Duration::from_secs(10), Duration::from_secs(4))
    );
    assert_eq!(
        (config.ai.timeout, config.ai.stream_timeout),
        (Duration::from_mins(3), Duration::from_mins(3))
    );
    assert_eq!(config.iris.client.timeout, Duration::from_secs(10));
}

#[test]
fn feature_defaults_apply_when_unset() {
    let config = defaults();
    assert_eq!(
        (
            config.image.provider,
            config.image.generation_model.as_str(),
            config.image.edit_model.as_str(),
            config.image.size.as_str(),
            config.image.aspect_ratio.as_str(),
            config.image.thinking_level.as_str(),
        ),
        (
            ImageProvider::Gemini,
            "gemini-nano-banana-3",
            "gemini-nano-banana-3",
            "2K",
            "",
            "medium",
        )
    );
    assert_eq!(config.hangang.api_url, "https://api.hangang.life/");
    assert_eq!(
        (
            config.guard.cache_ttl,
            config.guard.cache_size,
            config.guard.rulepacks_dir
        ),
        (Duration::from_hours(1), 10_000, None)
    );
    assert_eq!(
        (
            config.mention_inbox.enabled,
            config.mention_inbox.recent_window
        ),
        (true, Duration::from_mins(10))
    );
    assert_eq!(
        (
            config.session.ttl,
            config.session.max_count,
            config.session.max_pinned,
            config.session.max_list_size,
        ),
        (Duration::from_hours(24), 20, 10, 20)
    );
    assert_eq!(
        config.state_db_path.to_str(),
        Some("/var/lib/chatbotrs/state/chatbot.db")
    );
}

#[test]
fn openai_draw_defaults_apply_when_selected() {
    let openai_draw = Fixture::new().set("IMAGE_PROVIDER", "openai").config();
    assert_eq!(
        (
            openai_draw.image.provider,
            openai_draw.image.generation_model.as_str(),
            openai_draw.image.edit_model.as_str(),
            openai_draw.image.size.as_str(),
        ),
        (
            ImageProvider::OpenAi,
            "gpt-5.6-terra",
            "gpt-image-2",
            "1024x1536",
        )
    );
}

fn assert_unparsable(value: &str, keys: &[&str]) {
    for key in keys {
        let error = Fixture::new().set(key, value).load().unwrap_err();
        let text = error.to_string();
        assert!(matches!(error, Error::Load(_)), "{key}: {text}");
        assert!(text.starts_with("load bot config: "), "{text}");
        assert!(text.contains(&format!("load {key}: ")), "{text}");
        assert!(!text.contains(value), "{text}");
    }
}

#[test]
fn rejects_unparsable_integers_without_echoing_them() {
    assert_unparsable(
        "12abc",
        &[
            "LOG_MAX_SIZE_MB",
            "ADMIN_RATE_LIMIT",
            "GUARD_CACHE_SIZE",
            "AI_USAGE_RETENTION_DAYS",
            "IMAGE_QUOTA_DAILY",
            "AI_BREAKER_FAILURE_COUNT",
            "SESSION_MAX_COUNT",
            "MENTION_INBOX_PRUNE_BATCH_SIZE",
        ],
    );
}

#[test]
fn rejects_unparsable_flags_without_echoing_them() {
    assert_unparsable(
        "maybe",
        &[
            "LOG_COMPRESS",
            "METRICS_ENABLED",
            "READY_RUNTIME_PUBLIC",
            "ADMIN_ENABLED",
            "GUARD_ESCALATION_ENABLED",
            "TOSSINVEST_ENABLED",
            "AI_BREAKER_ENABLED",
            "MENTION_INBOX_ENABLED",
        ],
    );
}

#[test]
fn rejects_unparsable_durations_without_echoing_them() {
    assert_unparsable(
        "30sec",
        &[
            "READY_TIMEOUT",
            "GUARD_CACHE_TTL",
            "HTTP_READ_TIMEOUT",
            "WEB_SEARCH_GROUNDING_TIMEOUT",
            "IMAGE_GENERATION_GROUNDING_TIMEOUT",
            "SESSION_TTL",
            "AI_TIMEOUT",
            "STREAM_NOTIFY_SECOND_DELAY",
            "MENTION_INBOX_RECENT_WINDOW",
        ],
    );
}

#[test]
fn breaker_counts_must_fit_u32() {
    for key in [
        "AI_BREAKER_FAILURE_COUNT",
        "AI_BREAKER_HALF_OPEN_MAX_REQUESTS",
    ] {
        for value in ["-1", "4294967296"] {
            let failures = Fixture::new()
                .set("AI_BREAKER_ENABLED", "false")
                .set(key, value)
                .failures();
            assert_contains(&failures, &format!("load {key}:"));
        }
    }
    let config = Fixture::new()
        .set("AI_BREAKER_FAILURE_COUNT", "4294967295")
        .config();
    assert_eq!(
        config.ai.breaker.map(|breaker| breaker.failure_count),
        Some(u32::MAX)
    );
}

#[test]
fn access_collections_reject_malformed_entries_without_leaking_them() {
    let nickname = "고슴도치";
    for (key, value) in [
        ("DESIGNATED_USER_NAMES", format!("{ROOM_USER} {nickname}")),
        ("DESIGNATED_USER_NAMES", format!("{ROOM_USER}=")),
        (
            "DESIGNATED_USER_NAMES",
            format!("{ROOM_USER}={nickname},{ROOM_USER}=라쿤"),
        ),
        (
            "ADMIN_USER_ROLES",
            "5011091868391606111 operator".to_owned(),
        ),
        (
            "NICKNAME_HISTORY_DISPLAY_LIMITS",
            format!("{ROOM_USER}:{nickname}"),
        ),
    ] {
        let failures = Fixture::new().set(key, &value).failures();
        assert_contains(&failures, &format!("load {key}: "));
        for secret in ["18219201472247343", "5011091868391606111", nickname, "라쿤"] {
            assert_lacks(&failures, secret);
        }
    }
}

#[test]
fn room_display_keys_must_be_room_scoped() {
    for (key, value, wanted) in [
        (
            "DESIGNATED_USER_NAMES",
            "901/902:a,legacy-user-sentinel:b",
            "1 of 2 entries are not roomID/userID keys",
        ),
        (
            "DESIGNATED_USER_NAMES",
            "/legacy-user-sentinel:b",
            "1 of 1 entries are not roomID/userID keys",
        ),
        (
            "NICKNAME_HISTORY_DISPLAY_LIMITS",
            "901/902:5,legacy-user-sentinel:3",
            "entry #2 of 2: key is not roomID/userID",
        ),
        (
            "NICKNAME_HISTORY_DISPLAY_LIMITS",
            "901/:3",
            "entry #1 of 1: key is not roomID/userID",
        ),
        (
            "NICKNAME_HISTORY_DISPLAY_LIMITS",
            "r/zeta:5,r/alpha:0,r/mid:3",
            "entry #2 of 3: value is not a positive integer",
        ),
    ] {
        let failures = Fixture::new().set(key, value).failures();
        assert_contains(&failures, wanted);
        assert_lacks(&failures, "legacy-user-sentinel");
    }
    let config = Fixture::new()
        .unset("NICKNAME_HISTORY_DISPLAY_LIMITS")
        .config();
    assert!(config.access.nickname_history_display_limits.is_empty());
}

#[test]
fn admin_role_problems_count_entries_without_ids() {
    let problems = Fixture::new()
        .set("ADMIN_USER_IDS", "5011091868391606111")
        .set(
            "ADMIN_USER_ROLES",
            "5011091868391606111:super,18219201472247343:operator",
        )
        .problems();
    assert_contains(
        &problems,
        "ADMIN_USER_ROLES: 1 entry with a role outside viewer, operator, admin",
    );
    assert_contains(
        &problems,
        "ADMIN_USER_ROLES: 1 entry with a userId absent from ADMIN_USER_IDS",
    );
    assert_lacks(&problems, "5011091868391606111");
    let plural = Fixture::new()
        .set("ADMIN_USER_ROLES", "a:super,b:root,c:operator,d:admin")
        .problems();
    assert_contains(
        &plural,
        "ADMIN_USER_ROLES: 2 entries with a role outside viewer, operator, admin",
    );
    assert_contains(
        &plural,
        "ADMIN_USER_ROLES: 2 entries with a userId absent from ADMIN_USER_IDS",
    );
}

#[test]
fn secret_files_fail_closed() {
    let mut fixture = Fixture::new();
    let open = fixture.secret_file("open-token", ADMIN_TOKEN, 0o644);
    fixture.set("ADMIN_TOKEN_FILE", &open);
    assert_contains(
        &fixture.failures(),
        "load ADMIN_TOKEN: resolve ADMIN_TOKEN_FILE: ",
    );
    let both = Fixture::new()
        .set("IRIS_BOT_TOKEN_FILE", "/nonexistent")
        .failures();
    assert_contains(
        &both,
        "load IRIS_BOT_TOKEN: envutil: IRIS_BOT_TOKEN and IRIS_BOT_TOKEN_FILE are both set",
    );
    let inline = Fixture::new().set("VALKEY_PASSWORD", "inline").failures();
    assert_contains(
        &inline,
        "VALKEY_PASSWORD must be provided through VALKEY_PASSWORD_FILE",
    );
}

#[test]
fn errors_render_field_prefixes() {
    let invalid = Fixture::new()
        .set("SESSION_TTL", "500ms")
        .load()
        .unwrap_err();
    assert_eq!(
        invalid.to_string(),
        "validate loaded bot config: validate bot config: SESSION_TTL must be >= 1s"
    );
}
