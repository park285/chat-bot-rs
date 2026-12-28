#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum FailureReason {
    InsufficientGenerationBudget,
    DeadlineExceeded,
    Canceled,
    RateLimited,
    #[strum(serialize = "provider_4xx")]
    Provider4xx,
    #[strum(serialize = "provider_5xx")]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum InputTokenPreflightOutcome {
    Counted,
    Skipped,
    Failed,
}

impl InputTokenPreflightOutcome {
    pub const ALL: [Self; 3] = [Self::Counted, Self::Skipped, Self::Failed];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum InputTokenPreflightReason {
    None,
    InvalidRequest,
    NotFound,
    #[strum(serialize = "provider_4xx")]
    Provider4xx,
    #[strum(serialize = "provider_5xx")]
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
