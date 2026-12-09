use std::time::{Duration, Instant, SystemTime};

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use uuid::Builder;

const MAX_DURATION: Duration = Duration::from_hours(24);
const LABEL_MAX_BYTES: usize = 128;
const REQUEST_OPERATION: &str = "request";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    OpenAi,
    DeepSeek,
    Vertex,
    GeminiApi,
    Anthropic,
    AnthropicCompatible,
    Chatbot,
}

impl Provider {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::DeepSeek => "deepseek",
            Self::Vertex => "vertex",
            Self::GeminiApi => "gemini_api",
            Self::Anthropic => "anthropic",
            Self::AnthropicCompatible => "anthropic_compatible",
            Self::Chatbot => "chatbot",
        }
    }

    fn records(self, operation: &str) -> bool {
        matches!(self, Self::Chatbot) == (operation == REQUEST_OPERATION)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed,
    Canceled,
    Unknown,
}

impl Outcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub reported: bool,
    pub input: i64,
    pub output: i64,
    pub cached_input: i64,
    pub cache_write: i64,
    pub reasoning_output: i64,
}

impl Usage {
    const fn is_valid(&self) -> bool {
        self.input >= 0
            && self.output >= 0
            && self.cached_input >= 0
            && self.cache_write >= 0
            && self.reasoning_output >= 0
            && self.cached_input <= self.input
            && self.reasoning_output <= self.output
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Billing {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service_tier: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billable_search_requests: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageUsage>,
}

impl Billing {
    fn is_valid(&self, search_requests: i64) -> bool {
        let billable = self
            .billable_search_requests
            .is_none_or(|billable| (0..=search_requests).contains(&billable));
        let image = self.image.is_none_or(|image| {
            image.text_input >= 0
                && image.image_input >= 0
                && image.image_output.is_none_or(|output| output >= 0)
        });
        billable && image && (self.service_tier.is_empty() || is_label(&self.service_tier))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ImageUsage {
    pub text_input: i64,
    pub image_input: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_output: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Observation {
    pub id: String,
    pub provider: Provider,
    pub model: String,
    pub region: String,
    pub operation: String,
    pub started_at: SystemTime,
    pub duration: Duration,
    pub outcome: Option<Outcome>,
    pub usage: Usage,
    pub billing: Billing,
    pub search_requests: i64,
    pub additional_cost_unknown: bool,
    clock: Instant,
}

impl Observation {
    pub fn start(
        provider: Provider,
        model: impl Into<String>,
        region: impl Into<String>,
        operation: impl Into<String>,
    ) -> Self {
        Self {
            id: random_id(),
            provider,
            model: model.into(),
            region: region.into(),
            operation: operation.into(),
            started_at: SystemTime::now(),
            duration: Duration::ZERO,
            outcome: None,
            usage: Usage::default(),
            billing: Billing::default(),
            search_requests: 0,
            additional_cost_unknown: false,
            clock: Instant::now(),
        }
    }

    #[must_use]
    pub fn finish(mut self, usage: Usage, outcome: Outcome) -> Self {
        self.duration = self.clock.elapsed();
        self.usage = usage;
        self.outcome = Some(outcome);
        self
    }

    pub fn is_valid(&self) -> bool {
        self.provider.records(&self.operation)
            && is_label(&self.model)
            && is_label(&self.operation)
            && self.duration <= MAX_DURATION
            && self.search_requests >= 0
            && self.usage.is_valid()
            && self.billing.is_valid(self.search_requests)
            && self.outcome.is_some()
    }
}

pub trait Recorder: Send + Sync {
    fn record(&self, observation: Observation);
}

pub fn is_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= LABEL_MAX_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub fn operation<'a>(requested: Option<&'a str>, fallback: &'a str) -> &'a str {
    requested
        .filter(|operation| is_label(operation))
        .unwrap_or(fallback)
}

fn random_id() -> String {
    let mut bytes = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("operating system random source");
    Builder::from_random_bytes(bytes).into_uuid().to_string()
}
