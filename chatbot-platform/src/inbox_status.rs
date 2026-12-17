use std::time::Duration;

pub const OUTCOME_UNKNOWN: &str = "outcome_unknown";
pub const PERMANENT_FAILURE: &str = "permanent";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadReason {
    Permanent,
    MaxAttempts,
    DecodeFailure,
    OutcomeUnknown,
}

impl DeadReason {
    pub const ALL: [Self; 4] = [
        Self::Permanent,
        Self::MaxAttempts,
        Self::DecodeFailure,
        Self::OutcomeUnknown,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Permanent => 0,
            Self::MaxAttempts => 1,
            Self::DecodeFailure => 2,
            Self::OutcomeUnknown => 3,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Permanent => PERMANENT_FAILURE,
            Self::MaxAttempts => "max_attempts",
            Self::DecodeFailure => "decode_failure",
            Self::OutcomeUnknown => OUTCOME_UNKNOWN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionLabel {
    Succeeded,
    Retry,
    Dead,
    Stale,
    ClaimLost,
    Failed,
    Released,
}

impl TransitionLabel {
    pub const ALL: [Self; 7] = [
        Self::Succeeded,
        Self::Retry,
        Self::Dead,
        Self::Stale,
        Self::ClaimLost,
        Self::Failed,
        Self::Released,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Retry => "retry",
            Self::Dead => "dead",
            Self::Stale => "stale",
            Self::ClaimLost => "claim_lost",
            Self::Failed => "failed",
            Self::Released => "released",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostics {
    pub transitions: [(TransitionLabel, u64); 7],
    pub dead_reasons: [(DeadReason, u64); 4],
    pub dead_rows: usize,
    pub unresolved_dead_rows: usize,
    pub oldest_retry_age: Duration,
    pub oldest_dead_age: Duration,
    pub local_buffered_depth: usize,
    pub oldest_local_buffered_age: Duration,
}

impl Diagnostics {
    pub const fn transition(&self, label: TransitionLabel) -> u64 {
        self.transitions[label as usize].1
    }

    pub const fn dead_reason(&self, reason: DeadReason) -> u64 {
        self.dead_reasons[reason.index()].1
    }
}
