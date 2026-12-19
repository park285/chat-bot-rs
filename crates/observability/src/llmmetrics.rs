#[cfg(test)]
mod tests;

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailureReason {
    InsufficientGenerationBudget,
    DeadlineExceeded,
    Canceled,
    RateLimited,
    Provider4xx,
    Provider5xx,
    TransportError,
    GeneratorError,
}

impl FailureReason {
    pub const ALL: [Self; 8] = [
        Self::InsufficientGenerationBudget,
        Self::DeadlineExceeded,
        Self::Canceled,
        Self::RateLimited,
        Self::Provider4xx,
        Self::Provider5xx,
        Self::TransportError,
        Self::GeneratorError,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientGenerationBudget => "insufficient_generation_budget",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::Canceled => "canceled",
            Self::RateLimited => "rate_limited",
            Self::Provider4xx => "provider_4xx",
            Self::Provider5xx => "provider_5xx",
            Self::TransportError => "transport_error",
            Self::GeneratorError => "generator_error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputTokenPreflightOutcome {
    Counted,
    Skipped,
    Failed,
}

impl InputTokenPreflightOutcome {
    pub const ALL: [Self; 3] = [Self::Counted, Self::Skipped, Self::Failed];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Counted => "counted",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputTokenPreflightReason {
    None,
    InvalidRequest,
    NotFound,
    Provider4xx,
    Provider5xx,
    RateLimited,
    Unsupported,
    DeadlineExceeded,
    Canceled,
    Unknown,
}

impl InputTokenPreflightReason {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::InvalidRequest,
        Self::NotFound,
        Self::Provider4xx,
        Self::Provider5xx,
        Self::RateLimited,
        Self::Unsupported,
        Self::DeadlineExceeded,
        Self::Canceled,
        Self::Unknown,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::InvalidRequest => "invalid_request",
            Self::NotFound => "not_found",
            Self::Provider4xx => "provider_4xx",
            Self::Provider5xx => "provider_5xx",
            Self::RateLimited => "rate_limited",
            Self::Unsupported => "unsupported",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::Canceled => "canceled",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InputTokenPreflight {
    outcome: InputTokenPreflightOutcome,
    reason: InputTokenPreflightReason,
}

impl InputTokenPreflight {
    pub const COUNTED: Self = Self {
        outcome: InputTokenPreflightOutcome::Counted,
        reason: InputTokenPreflightReason::None,
    };

    pub fn new(
        outcome: InputTokenPreflightOutcome,
        reason: InputTokenPreflightReason,
    ) -> Option<Self> {
        let counted = outcome == InputTokenPreflightOutcome::Counted;
        let without_reason = reason == InputTokenPreflightReason::None;
        (counted == without_reason).then_some(Self { outcome, reason })
    }

    pub const fn outcome(self) -> InputTokenPreflightOutcome {
        self.outcome
    }

    pub const fn reason(self) -> InputTokenPreflightReason {
        self.reason
    }
}

macro_rules! display_label {
    ($($label:ty),+) => {
        $(impl fmt::Display for $label {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        })+
    };
}

display_label!(
    FailureReason,
    InputTokenPreflightOutcome,
    InputTokenPreflightReason
);
