use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use logging::{LogLevel, Policy};

use super::reader::Reader;
use super::{
    checks::{at_least_one, failed, non_zero},
    secret::Secret,
};

pub const MIN_TOKEN_BYTES: usize = 32;
const DEFAULT_GUARD_CACHE_SIZE: usize = 10_000;
const DEFAULT_GUARD_CACHE_TTL: Duration = Duration::from_hours(1);

const LOG_POLICY: Policy = Policy {
    privacy_keys: &["room", "thread_id", "session_thread_id"],
    dotted_groups: false,
};

fn log_level(raw: &str) -> Option<LogLevel> {
    match raw.trim().to_lowercase().as_str() {
        "debug" => Some(LogLevel::Debug),
        "info" | "" => Some(LogLevel::Info),
        "warn" | "warning" => Some(LogLevel::Warn),
        "error" => Some(LogLevel::Error),
        _ => None,
    }
}

pub(super) fn read_log(reader: &mut Reader<'_>) -> logging::Config {
    let raw_level = reader.string("LOG_LEVEL", "info");
    let level = log_level(&raw_level).unwrap_or_else(|| {
        reader.fail("LOG_LEVEL", format!("invalid LOG_LEVEL {raw_level:?}"));
        LogLevel::Info
    });
    if reader.string("LOG_FORMAT", "json") != "json" {
        reader.problem("LOG_FORMAT must be json");
    }
    let log = logging::Config {
        level,
        dir: Some(reader.path("LOG_DIR", "logs")),
        file: reader.string("LOG_FILE", "bot.log"),
        max_size_mb: reader.count("LOG_MAX_SIZE_MB", 5),
        max_backups: reader.count("LOG_MAX_BACKUPS", 5),
        max_age_days: reader.count("LOG_MAX_AGE_DAYS", 30),
        compress: reader.flag("LOG_COMPRESS", true),
        policy: LOG_POLICY,
    };
    for problem in at_least_one(&[
        ("LOG_MAX_SIZE_MB", log.max_size_mb),
        ("LOG_MAX_BACKUPS", log.max_backups),
        ("LOG_MAX_AGE_DAYS", log.max_age_days),
    ]) {
        reader.problem(problem);
    }
    log
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub addr: String,
    pub allow_non_loopback: bool,
}

impl Listener {
    pub(super) fn read(reader: &mut Reader<'_>, addr_key: &str, allow_key: &str) -> Option<Self> {
        let addr = reader.string(addr_key, "");
        let allow_non_loopback = reader.flag(allow_key, false);
        (!addr.is_empty()).then_some(Self {
            addr,
            allow_non_loopback,
        })
    }

    pub fn permitted(&self) -> bool {
        self.allow_non_loopback || is_loopback_bind(&self.addr)
    }
}

pub fn is_loopback_bind(addr: &str) -> bool {
    let trimmed = addr.trim();
    let host = split_host(trimmed).unwrap_or(trimmed).trim();
    !host.is_empty()
        && (host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.to_canonical().is_loopback()))
}

fn split_host(addr: &str) -> Option<&str> {
    if let Some(bracketed) = addr.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        return tail.starts_with(':').then_some(host);
    }
    let (host, _) = addr.rsplit_once(':')?;
    (!host.contains(':')).then_some(host)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub enabled: bool,
    pub public: bool,
    pub listener: Option<Listener>,
    pub auth_token: Secret,
}

impl Metrics {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            enabled: reader.flag("METRICS_ENABLED", false),
            public: reader.flag("METRICS_PUBLIC_ENABLED", false),
            listener: Listener::read(
                reader,
                "CHATBOTRS_METRICS_ADDR",
                "CHATBOTRS_METRICS_ALLOW_NON_LOOPBACK",
            ),
            auth_token: reader.file_only_secret("CHATBOTRS_METRICS_AUTH_TOKEN"),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        let strong = self.auth_token.expose().trim().len() >= MIN_TOKEN_BYTES;
        let listener = self.listener.as_ref();
        failed(&[
            (
                listener.is_none_or(Listener::permitted),
                "CHATBOTRS_METRICS_ADDR must bind to loopback (set CHATBOTRS_METRICS_ALLOW_NON_LOOPBACK=true to override)",
            ),
            (
                listener.is_none() || strong,
                "CHATBOTRS_METRICS_AUTH_TOKEN must contain at least 32 bytes when CHATBOTRS_METRICS_ADDR is set (/metrics is served on the dedicated metrics listener, loopback included)",
            ),
            (
                !self.public || strong,
                "CHATBOTRS_METRICS_AUTH_TOKEN must contain at least 32 bytes when METRICS_PUBLIC_ENABLED=true (/metrics is served on the public webhook listener)",
            ),
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub cache_ttl: Duration,
    pub timeout: Duration,
    pub runtime_public: bool,
}

impl Ready {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            cache_ttl: reader.duration("READY_CACHE_TTL", Duration::from_secs(10)),
            timeout: reader.duration("READY_TIMEOUT", Duration::from_secs(4)),
            runtime_public: reader.flag("READY_RUNTIME_PUBLIC", false),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        non_zero(&[
            ("READY_CACHE_TTL", self.cache_ttl),
            ("READY_TIMEOUT", self.timeout),
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HttpTimeouts {
    pub read_header: Duration,
    pub read: Duration,
    pub shutdown: Duration,
}

impl HttpTimeouts {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            read_header: reader.duration("HTTP_READ_HEADER_TIMEOUT", Duration::from_secs(5)),
            read: reader.duration("HTTP_READ_TIMEOUT", Duration::from_secs(30)),
            shutdown: reader.duration("HTTP_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        non_zero(&[
            ("HTTP_READ_HEADER_TIMEOUT", self.read_header),
            ("HTTP_READ_TIMEOUT", self.read),
            ("HTTP_SHUTDOWN_TIMEOUT", self.shutdown),
        ])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Valkey {
    pub url: Secret,
    pub username: String,
    pub password: Secret,
    pub tls_ca_file: Option<PathBuf>,
}

impl<'a> From<&'a Valkey> for chatbot_platform::valkey::Settings<'a> {
    fn from(valkey: &'a Valkey) -> Self {
        Self {
            url: valkey.url.expose(),
            username: &valkey.username,
            password: valkey.password.expose(),
            tls_ca_file: valkey.tls_ca_file.as_deref(),
        }
    }
}

impl Valkey {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let url = reader.secret("VALKEY_URL");
        let password = reader.file_only_secret("VALKEY_PASSWORD");
        let tls_ca_file = reader.string("VALKEY_TLS_CA_FILE", "");
        Self {
            url,
            username: reader.string("VALKEY_USERNAME", ""),
            password,
            tls_ca_file: (!tls_ca_file.is_empty()).then(|| PathBuf::from(tls_ca_file)),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        if self.url.is_empty() {
            return vec!["VALKEY_URL is required".to_owned()];
        }
        failed(&[(
            self.username.is_empty() == self.password.is_empty(),
            "VALKEY_USERNAME and VALKEY_PASSWORD_FILE must be configured together",
        )])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assets {
    pub prompts: PathBuf,
    pub personas: PathBuf,
    pub skills_dir: PathBuf,
    pub response_schema_dir: PathBuf,
    pub ui_labels: PathBuf,
    pub response_renderer: PathBuf,
    pub messages: PathBuf,
}

impl Assets {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            prompts: reader.path("PROMPTS_PATH", "configs/prompts.ko.yml"),
            personas: reader.path("PERSONAS_PATH", "configs/personas.yml"),
            skills_dir: reader.path("SKILLS_DIR", "configs/skills"),
            response_schema_dir: reader.path("RESPONSE_SCHEMA_DIR", "configs/schemas"),
            ui_labels: reader.path("UI_LABELS_PATH", "configs/ui_labels.yml"),
            response_renderer: reader
                .path("RESPONSE_RENDERER_PATH", "configs/response_renderer.yml"),
            messages: reader.path("MESSAGES_PATH", "configs/messages.ko.yml"),
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        [
            path_problem(
                &self.response_schema_dir,
                std::fs::Metadata::is_dir,
                "RESPONSE_SCHEMA_DIR must point to an existing directory",
            ),
            path_problem(
                &self.ui_labels,
                std::fs::Metadata::is_file,
                "UI_LABELS_PATH must point to an existing file",
            ),
            path_problem(
                &self.response_renderer,
                std::fs::Metadata::is_file,
                "RESPONSE_RENDERER_PATH must point to an existing file",
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn path_problem(
    path: &Path,
    expected: fn(&std::fs::Metadata) -> bool,
    message: &str,
) -> Option<String> {
    match path.metadata() {
        Ok(metadata) if expected(&metadata) => None,
        Ok(_) => Some(message.to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(message.to_owned()),
        Err(error) => Some(format!("{message}: {error}")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuardEscalation {
    pub window: Duration,
    pub threshold: u64,
    pub base_mute: Duration,
    pub max_mute: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guard {
    pub enabled: bool,
    pub rulepacks_dir: Option<PathBuf>,
    pub cache_size: usize,
    pub cache_ttl: Duration,
    pub escalation: Option<GuardEscalation>,
}

impl Guard {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let rulepacks_dir = reader.path("GUARD_RULEPACKS_DIR", "");
        let cache_size = usize::try_from(reader.count("GUARD_CACHE_SIZE", 10_000))
            .ok()
            .filter(|size| *size > 0)
            .unwrap_or(DEFAULT_GUARD_CACHE_SIZE);
        let cache_ttl = reader.duration("GUARD_CACHE_TTL", DEFAULT_GUARD_CACHE_TTL);
        Self {
            enabled: reader.flag("GUARD_ENABLED", true),
            rulepacks_dir: (!rulepacks_dir.as_os_str().is_empty())
                .then(|| rulepacks_dir.components().collect()),
            cache_size,
            cache_ttl: if cache_ttl.is_zero() {
                DEFAULT_GUARD_CACHE_TTL
            } else {
                cache_ttl
            },
            escalation: Self::read_escalation(reader),
        }
    }

    fn read_escalation(reader: &mut Reader<'_>) -> Option<GuardEscalation> {
        let enabled = reader.flag("GUARD_ESCALATION_ENABLED", false);
        let escalation = GuardEscalation {
            window: reader.duration("GUARD_ESCALATION_WINDOW", Duration::from_mins(1)),
            threshold: reader.count("GUARD_ESCALATION_THRESHOLD", 5),
            base_mute: reader.duration("GUARD_ESCALATION_BASE_MUTE", Duration::from_mins(5)),
            max_mute: reader.duration("GUARD_ESCALATION_MAX_MUTE", Duration::from_hours(1)),
        };
        enabled.then_some(escalation)
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let Some(escalation) = self.escalation else {
            return Vec::new();
        };
        let mut problems = at_least_one(&[("GUARD_ESCALATION_THRESHOLD", escalation.threshold)]);
        problems.extend(non_zero(&[
            ("GUARD_ESCALATION_WINDOW", escalation.window),
            ("GUARD_ESCALATION_BASE_MUTE", escalation.base_mute),
            ("GUARD_ESCALATION_MAX_MUTE", escalation.max_mute),
        ]));
        problems.extend(failed(&[(
            escalation.max_mute >= escalation.base_mute,
            "GUARD_ESCALATION_MAX_MUTE must be >= GUARD_ESCALATION_BASE_MUTE",
        )]));
        problems
    }
}
