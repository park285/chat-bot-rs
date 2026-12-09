use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::time::Duration;

use super::reader::Reader;
use super::runtime::Image;
use super::{
    DEFAULT_CHAT_MODEL, DEFAULT_VERTEX_CHAT_MODEL, Secret, at_least_one, failed, non_zero,
};
use crate::ai::attempt::Policy;
use crate::ai::{is_claude_family, is_gpt56_family};

const MAX_ATTEMPTS: RangeInclusive<u64> = 1..=5;
const DEFAULT_HEDGE_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatProvider {
    OpenAi,
    DeepSeek,
    Vertex,
    Anthropic,
    Gemini,
}

impl ChatProvider {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "openai" => Some(Self::OpenAi),
            "deepseek" => Some(Self::DeepSeek),
            "vertex" => Some(Self::Vertex),
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::DeepSeek => "deepseek",
            Self::Vertex => "vertex",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    pub const fn has_builtin_search_tool(self) -> bool {
        matches!(self, Self::Vertex | Self::Gemini | Self::Anthropic)
    }

    pub const fn rejects_native_web_search(self) -> bool {
        matches!(self, Self::DeepSeek)
    }

    const fn default_model(self) -> &'static str {
        match self {
            Self::OpenAi => DEFAULT_CHAT_MODEL,
            Self::Vertex => DEFAULT_VERTEX_CHAT_MODEL,
            Self::DeepSeek | Self::Anthropic | Self::Gemini => "",
        }
    }

    pub(super) fn model_family_problems(self, ai: &Ai, image: &Image) -> Vec<String> {
        let wants_claude = match self {
            Self::OpenAi | Self::DeepSeek => false,
            Self::Anthropic => true,
            Self::Vertex | Self::Gemini => return Vec::new(),
        };
        let settings = [
            ("CHAT_MODEL", Some(ai.chat_model.as_str())),
            ("IMAGE_VISION_MODEL", image.vision_model.as_deref()),
        ];
        settings
            .into_iter()
            .filter_map(|(key, model)| {
                model
                    .filter(|model| !model.is_empty())
                    .map(|model| (key, model))
            })
            .filter(|(_, model)| is_claude_family(model) != wants_claude)
            .map(|(key, _)| {
                if wants_claude {
                    format!("{key} must be a claude-* model when CHAT_PROVIDER={self}")
                } else {
                    format!("{key} must not be a claude-* model when CHAT_PROVIDER={self}")
                }
            })
            .collect()
    }
}

impl fmt::Display for ChatProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vertex {
    pub project: String,
    pub location: String,
    pub thinking_level: String,
    pub service_tier: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anthropic {
    pub api_key: Secret,
    pub workspace_id: String,
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gemini {
    pub api_key: Secret,
    pub thinking_level: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub provider: ChatProvider,
    pub vertex: Vertex,
    pub anthropic: Anthropic,
    pub gemini: Gemini,
}

impl Chat {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let raw_provider = reader.lowercase("CHAT_PROVIDER", "openai");
        let provider = ChatProvider::parse(&raw_provider).unwrap_or_else(|| {
            reader.fail(
                "CHAT_PROVIDER",
                "CHAT_PROVIDER must be openai, deepseek, vertex, anthropic, or gemini",
            );
            ChatProvider::OpenAi
        });
        Self {
            provider,
            vertex: Vertex {
                project: reader.string("GOOGLE_CLOUD_PROJECT", ""),
                location: reader.lowercase("GOOGLE_CLOUD_LOCATION", ""),
                thinking_level: reader.lowercase("VERTEX_THINKING_LEVEL", "low"),
                service_tier: reader.lowercase("VERTEX_SERVICE_TIER", "standard"),
            },
            anthropic: Anthropic {
                effort: reader.lowercase("ANTHROPIC_EFFORT", ""),
                workspace_id: reader.string("ANTHROPIC_WORKSPACE_ID", ""),
                api_key: reader.secret("ANTHROPIC_API_KEY"),
            },
            gemini: Gemini {
                thinking_level: reader.lowercase("GEMINI_THINKING_LEVEL", "low"),
                api_key: reader.secret("GEMINI_API_KEY"),
            },
        }
    }

    pub(super) fn problems(&self, ai: &Ai) -> Vec<String> {
        match self.provider {
            ChatProvider::OpenAi => Vec::new(),
            ChatProvider::DeepSeek => failed(&[(
                !ai.deepseek_api_key.is_empty(),
                "DEEPSEEK_API_KEY or DEEPSEEK_API_KEY_FILE is required when CHAT_PROVIDER=deepseek",
            )]),
            ChatProvider::Vertex => self.vertex.problems(),
            ChatProvider::Anthropic => self.anthropic.problems(&ai.chat_model),
            ChatProvider::Gemini => self.gemini.problems(&ai.chat_model),
        }
    }
}

impl Vertex {
    fn problems(&self) -> Vec<String> {
        failed(&[
            (
                !self.project.is_empty(),
                "GOOGLE_CLOUD_PROJECT is required when CHAT_PROVIDER=vertex",
            ),
            (
                !self.location.is_empty(),
                "GOOGLE_CLOUD_LOCATION is required when CHAT_PROVIDER=vertex",
            ),
            (
                matches!(self.location.as_str(), "" | "global"),
                "GOOGLE_CLOUD_LOCATION must be global when CHAT_PROVIDER=vertex",
            ),
            (
                matches!(self.thinking_level.as_str(), "" | "low" | "medium" | "high"),
                "VERTEX_THINKING_LEVEL must be low, medium, or high",
            ),
            (
                matches!(self.service_tier.as_str(), "" | "standard" | "priority"),
                "VERTEX_SERVICE_TIER must be standard or priority",
            ),
        ])
    }
}

impl Anthropic {
    fn problems(&self, chat_model: &str) -> Vec<String> {
        failed(&[
            (
                !self.api_key.is_empty(),
                "ANTHROPIC_API_KEY or ANTHROPIC_API_KEY_FILE is required when CHAT_PROVIDER=anthropic",
            ),
            (
                !chat_model.is_empty(),
                "CHAT_MODEL is required when CHAT_PROVIDER=anthropic",
            ),
            (
                matches!(
                    self.effort.as_str(),
                    "" | "low" | "medium" | "high" | "xhigh" | "max"
                ),
                "ANTHROPIC_EFFORT must be low, medium, high, xhigh, or max",
            ),
        ])
    }
}

impl Gemini {
    fn problems(&self, chat_model: &str) -> Vec<String> {
        failed(&[
            (
                !self.api_key.is_empty(),
                "GEMINI_API_KEY or GEMINI_API_KEY_FILE is required when CHAT_PROVIDER=gemini",
            ),
            (
                !chat_model.is_empty(),
                "CHAT_MODEL is required when CHAT_PROVIDER=gemini",
            ),
            (
                matches!(self.thinking_level.as_str(), "" | "low" | "medium" | "high"),
                "GEMINI_THINKING_LEVEL must be low, medium, or high",
            ),
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breaker {
    pub interval: Duration,
    pub open_timeout: Duration,
    pub failure_count: u32,
    pub half_open_max_requests: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ai {
    pub openai_api_key: Secret,
    pub deepseek_api_key: Secret,
    pub chat_model: String,
    pub reasoning_effort: String,
    pub max_idle_conns: u64,
    pub max_idle_conns_per_host: u64,
    pub breaker: Option<Breaker>,
    pub timeout: Duration,
    pub stream_timeout: Duration,
    pub dial_timeout: Duration,
    pub response_header_timeout: Duration,
    pub idle_conn_timeout: Duration,
    pub max_attempts: u64,
    pub hedge_after: Duration,
    pub context_windows: BTreeMap<String, u64>,
    pub context_window_fallback: Option<u64>,
}

impl Ai {
    pub(super) fn read(reader: &mut Reader<'_>, provider: ChatProvider) -> Self {
        Self {
            max_idle_conns: reader.count("AI_MAX_IDLE_CONNS", 20),
            max_idle_conns_per_host: reader.count("AI_MAX_IDLE_CONNS_PER_HOST", 20),
            breaker: read_breaker(reader),
            openai_api_key: reader.secret("OPENAI_API_KEY"),
            deepseek_api_key: reader.secret("DEEPSEEK_API_KEY"),
            chat_model: reader.string("CHAT_MODEL", provider.default_model()),
            reasoning_effort: reader.string("CHAT_REASONING_EFFORT", ""),
            context_windows: context_windows(reader),
            context_window_fallback: context_window_fallback(reader),
            timeout: read_timeout(reader),
            stream_timeout: reader.duration("AI_STREAM_TIMEOUT", Duration::from_mins(3)),
            dial_timeout: reader.duration("AI_DIAL_TIMEOUT", Duration::from_secs(3)),
            response_header_timeout: reader
                .duration("AI_RESPONSE_HEADER_TIMEOUT", Duration::from_mins(2)),
            idle_conn_timeout: reader.duration("AI_IDLE_CONN_TIMEOUT", Duration::from_secs(90)),
            max_attempts: reader.count("AI_MAX_ATTEMPTS", 3),
            hedge_after: read_hedge_after(reader),
        }
    }

    pub(super) fn problems(&self, requires_openai: bool) -> Vec<String> {
        let mut problems = failed(&[
            (
                !requires_openai || !self.openai_api_key.is_empty(),
                "OPENAI_API_KEY or OPENAI_API_KEY_FILE is required for openai chat or openai draw",
            ),
            (!self.chat_model.is_empty(), "CHAT_MODEL is required"),
        ]);
        problems.extend(at_least_one(&[
            ("AI_MAX_IDLE_CONNS", self.max_idle_conns),
            ("AI_MAX_IDLE_CONNS_PER_HOST", self.max_idle_conns_per_host),
        ]));
        problems.extend(failed(&[(
            self.max_idle_conns_per_host <= self.max_idle_conns,
            "AI_MAX_IDLE_CONNS_PER_HOST must be <= AI_MAX_IDLE_CONNS",
        )]));
        problems.extend(self.breaker.iter().flat_map(Breaker::problems));
        problems.extend(non_zero(&[
            ("AI_DIAL_TIMEOUT", self.dial_timeout),
            ("AI_RESPONSE_HEADER_TIMEOUT", self.response_header_timeout),
            ("AI_IDLE_CONN_TIMEOUT", self.idle_conn_timeout),
            ("AI_STREAM_TIMEOUT", self.stream_timeout),
        ]));
        problems.extend(failed(&[(
            MAX_ATTEMPTS.contains(&self.max_attempts),
            "AI_MAX_ATTEMPTS must be between 1 and 5",
        )]));
        problems
    }

    pub fn attempt_policy(&self) -> Option<Policy> {
        let max_attempts = u32::try_from(self.max_attempts)
            .ok()
            .and_then(NonZeroU32::new)?;
        Some(Policy {
            max_attempts,
            header_timeout: self.response_header_timeout,
            hedge_after: (!self.hedge_after.is_zero()).then_some(self.hedge_after),
            observer: None,
        })
    }
}

impl Breaker {
    fn problems(&self) -> Vec<String> {
        failed(&[
            (
                !self.interval.is_zero(),
                "AI_BREAKER_INTERVAL must be > 0 when breaker is enabled",
            ),
            (
                !self.open_timeout.is_zero(),
                "AI_BREAKER_OPEN_TIMEOUT must be > 0 when breaker is enabled",
            ),
            (
                self.failure_count >= 1,
                "AI_BREAKER_FAILURE_COUNT must be >= 1 when breaker is enabled",
            ),
            (
                self.half_open_max_requests >= 1,
                "AI_BREAKER_HALF_OPEN_MAX_REQUESTS must be >= 1 when breaker is enabled",
            ),
        ])
    }
}

fn read_breaker(reader: &mut Reader<'_>) -> Option<Breaker> {
    let enabled = reader.flag("AI_BREAKER_ENABLED", true);
    let breaker = Breaker {
        interval: reader.duration("AI_BREAKER_INTERVAL", Duration::from_mins(1)),
        open_timeout: reader.duration("AI_BREAKER_OPEN_TIMEOUT", Duration::from_secs(30)),
        failure_count: reader.uint32("AI_BREAKER_FAILURE_COUNT", 5),
        half_open_max_requests: reader.uint32("AI_BREAKER_HALF_OPEN_MAX_REQUESTS", 1),
    };
    enabled.then_some(breaker)
}

fn read_hedge_after(reader: &mut Reader<'_>) -> Duration {
    let nanos = reader
        .signed_duration("AI_HEDGE_AFTER", DEFAULT_HEDGE_AFTER)
        .unwrap_or(0);
    u64::try_from(nanos).map_or_else(
        |_| {
            reader.fail("AI_HEDGE_AFTER", "AI_HEDGE_AFTER must be >= 0");
            Duration::ZERO
        },
        Duration::from_nanos,
    )
}

fn read_timeout(reader: &mut Reader<'_>) -> Duration {
    let Some(timeout) = reader.signed_duration("AI_TIMEOUT", Duration::from_mins(3)) else {
        return Duration::ZERO;
    };
    match u64::try_from(timeout) {
        Ok(nanos) if nanos > 0 => Duration::from_nanos(nanos),
        _ => {
            reader.fail("AI_TIMEOUT", "AI_TIMEOUT must be > 0");
            Duration::ZERO
        }
    }
}

fn context_windows(reader: &mut Reader<'_>) -> BTreeMap<String, u64> {
    const KEY: &str = "AI_MODEL_CONTEXT_WINDOWS";
    let raw = reader.string(KEY, "");
    parse_context_windows(&raw).unwrap_or_else(|cause| {
        reader.fail(KEY, cause);
        BTreeMap::new()
    })
}

fn parse_context_windows(raw: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut windows = BTreeMap::new();
    for entry in raw
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (model, window) = entry
            .split_once('=')
            .ok_or_else(|| format!("entry {entry:?}: expected model=window"))?;
        let model = model.trim().to_lowercase();
        if model.is_empty() {
            return Err(format!("entry {entry:?}: empty model key"));
        }
        if let Some(family) = fixed_window_family(&model) {
            return Err(format!(
                "entry {entry:?}: {family} context window is fixed and cannot be overridden"
            ));
        }
        let window =
            positive_window(window.trim()).map_err(|cause| format!("entry {entry:?}: {cause}"))?;
        windows.insert(model, window);
    }
    Ok(windows)
}

fn fixed_window_family(model: &str) -> Option<&'static str> {
    if is_gpt56_family(model) {
        Some("gpt-5.6")
    } else {
        is_claude_family(model).then_some("claude")
    }
}

fn positive_window(raw: &str) -> Result<u64, &'static str> {
    let window: i64 = raw.parse().map_err(|_| "window must be an integer")?;
    u64::try_from(window)
        .ok()
        .filter(|window| *window > 0)
        .ok_or("window must be positive")
}

fn context_window_fallback(reader: &mut Reader<'_>) -> Option<u64> {
    const KEY: &str = "AI_MODEL_CONTEXT_WINDOW_FALLBACK";
    let raw = reader.string(KEY, "");
    if raw.is_empty() {
        return None;
    }
    positive_window(&raw)
        .map_err(|cause| reader.fail(KEY, format!("invalid window {raw:?}: {cause}")))
        .ok()
}
