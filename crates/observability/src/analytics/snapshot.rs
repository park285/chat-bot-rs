use std::str::FromStr;

use serde::{Serialize, Serializer};
use thiserror::Error;

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const I64_BOUND: f64 = 9_223_372_036_854_775_808.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Day,
    Week,
    Month,
}

impl Window {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
        }
    }

    pub const fn span_ms(self) -> i64 {
        match self {
            Self::Day => 24 * HOUR_MS,
            Self::Week => 7 * 24 * HOUR_MS,
            Self::Month => 30 * 24 * HOUR_MS,
        }
    }

    pub const fn bucket_ms(self) -> i64 {
        match self {
            Self::Day => 5 * MINUTE_MS,
            Self::Week => HOUR_MS,
            Self::Month => 6 * HOUR_MS,
        }
    }
}

impl FromStr for Window {
    type Err = WindowError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "24h" => Ok(Self::Day),
            "7d" => Ok(Self::Week),
            "30d" => Ok(Self::Month),
            _ => Err(WindowError),
        }
    }
}

impl Serialize for Window {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("window must be 24h, 7d, or 30d")]
pub struct WindowError;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub count: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub canceled: i64,
    pub unknown: i64,
    pub average_ms: Option<Millis>,
    pub p95_ms: Option<Millis>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_input_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_output_tokens: i64,
    pub usage_reported: i64,
    pub estimated_cost_usd: Option<String>,
    pub cost_complete: i64,
    pub search_requests: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Point {
    pub at: i64,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Group {
    pub provider: String,
    pub model: String,
    pub operation: String,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Aggregate {
    pub calls: Metrics,
    pub requests: Metrics,
    pub series: Vec<Point>,
    pub request_series: Vec<Point>,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: &'static str,
    pub window: Window,
    pub from: i64,
    pub to: i64,
    pub bucket_seconds: i64,
    pub generated_at: i64,
    pub available_since: Option<i64>,
    pub coverage: &'static str,
    pub recording_errors: u64,
    #[serde(flatten)]
    pub aggregate: Aggregate,
}

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Millis(pub f64);

impl Serialize for Millis {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(number) = *self;
        if number.fract() == 0.0 && (-I64_BOUND..I64_BOUND).contains(&number) {
            serializer.serialize_i64(chatbot_platform::numeric::saturating_i64(number))
        } else {
            serializer.serialize_f64(number)
        }
    }
}
