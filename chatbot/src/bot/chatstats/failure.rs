use std::error::Error;
use std::fmt;

use super::display::without_queries;
use super::events::MissingEventTime;
use crate::ai::GenerationError;
use crate::platform::errorchain::Chain;
use crate::platform::outputguard::Restricted;
use crate::prompt::{PromptError, ProtectionError};

pub type BoxError = Box<dyn Error + Send + Sync>;

pub fn redacted(error: &impl fmt::Display) -> String {
    without_queries(&error.to_string())
}

#[derive(Debug)]
pub enum StatsError {
    Page { before: i64, source: BoxError },
    MissingTime(MissingEventTime),
}

impl fmt::Display for StatsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Page { before, source } => write!(
                formatter,
                "load chat stats room events: get room events before {before}: {}",
                Chain(source.as_ref())
            ),
            Self::MissingTime(source) => {
                write!(
                    formatter,
                    "summarize chat stats room events: {}",
                    Chain(source)
                )
            }
        }
    }
}

impl Error for StatsError {}

#[derive(Debug)]
pub enum SummaryError {
    InvalidRoomId,
    Load(BoxError),
    Cursor(BoxError),
    GuardUnavailable,
    Prompt(&'static str, PromptError),
    Protection(ProtectionError),
    Generation(GenerationError),
    Restricted(Restricted),
    OutputProtectionCanceled,
    Deadline,
}

impl fmt::Display for SummaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoomId => {
                formatter.write_str("parse chat summary room id: parse room id: invalid chat id")
            }
            Self::Load(source) => write!(
                formatter,
                "load chat summary messages: load latest chat summary messages: {}",
                Chain(source.as_ref())
            ),
            Self::Cursor(source) => write!(formatter, "load chat summary cursor: {}", Chain(source.as_ref())),
            Self::GuardUnavailable => formatter.write_str(
                "generate chat summary answer: filter chat summary messages: check chat summary field: prompt guard unavailable",
            ),
            Self::Prompt(stage, source) => {
                write!(formatter, "generate chat summary answer: {stage}: {}", Chain(source))
            }
            Self::Protection(source) => write!(
                formatter,
                "generate chat summary answer: create chat summary generation protection: {}",
                Chain(source)
            ),
            Self::Generation(source) => write!(
                formatter,
                "generate chat summary answer: generate chat summary: {}",
                Chain(source)
            ),
            Self::Restricted(source) => write!(
                formatter,
                "generate chat summary answer: validate chat summary output: {}",
                Chain(source)
            ),
            Self::OutputProtectionCanceled => {
                formatter.write_str("generate chat summary answer: validate chat summary output: canceled")
            }
            Self::Deadline => {
                formatter.write_str("generate chat summary answer: deadline exceeded")
            }
        }
    }
}

impl Error for SummaryError {}

#[derive(Debug)]
pub enum Failure {
    QueueFull,
    QueueAgeExceeded,
    TimedOut,
    Panicked,
    Canceled,
    InvalidRoomId,
    Stats(StatsError),
    Volume(BoxError),
    Summary(SummaryError),
}

impl Failure {
    fn detail(&self) -> String {
        match self {
            Self::QueueFull => "chat summary queue is full".to_owned(),
            Self::QueueAgeExceeded => "chat summary queue age exceeded".to_owned(),
            Self::TimedOut => "chat summary job timed out".to_owned(),
            Self::Panicked => "chat summary job panicked".to_owned(),
            Self::Canceled => "chat summary job canceled".to_owned(),
            Self::InvalidRoomId => "parse room id: invalid chat id".to_owned(),
            Self::Stats(source) => format!("load chat stats: {source}"),
            Self::Volume(source) => format!("query member stats: {}", Chain(source.as_ref())),
            Self::Summary(source) => source.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&without_queries(&self.detail()))
    }
}

impl Error for Failure {}
