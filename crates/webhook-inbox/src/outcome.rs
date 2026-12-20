use workercontract::AttemptOutcome;

use chatbot_state::storage::webhook_inbox::{DeadReason, OUTCOME_UNKNOWN, PERMANENT_FAILURE};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Outcome {
    #[default]
    Success,
    Rejected,
    Stale,
    Panic,
    Shutdown,
    Timeout,
    Canceled,
    Failed,
    Permanent,
    Unknown,
}

impl Outcome {
    pub const ALL: [Self; 10] = [
        Self::Success,
        Self::Rejected,
        Self::Stale,
        Self::Panic,
        Self::Shutdown,
        Self::Timeout,
        Self::Canceled,
        Self::Failed,
        Self::Permanent,
        Self::Unknown,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Rejected => "rejected",
            Self::Stale => "stale",
            Self::Panic => "panic",
            Self::Shutdown => "shutdown",
            Self::Timeout => "timeout",
            Self::Canceled => "canceled",
            Self::Failed => "failed",
            Self::Permanent => PERMANENT_FAILURE,
            Self::Unknown => OUTCOME_UNKNOWN,
        }
    }

    pub const fn dead_reason(self) -> Option<DeadReason> {
        match self {
            Self::Permanent => Some(DeadReason::Permanent),
            Self::Unknown => Some(DeadReason::OutcomeUnknown),
            Self::Success
            | Self::Rejected
            | Self::Stale
            | Self::Panic
            | Self::Shutdown
            | Self::Timeout
            | Self::Canceled
            | Self::Failed => None,
        }
    }

    #[must_use]
    pub const fn combine(self, next: Self) -> Self {
        match (self, next) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (current, Self::Success) => current,
            (Self::Success, next) => next,
            (Self::Stale, _) | (_, Self::Stale) => Self::Stale,
            (Self::Permanent, _) | (_, Self::Permanent) => Self::Permanent,
            (Self::Rejected, next) => next,
            (current, _) => current,
        }
    }

    pub(super) const fn attempt(self) -> Option<AttemptOutcome> {
        match self {
            Self::Success => Some(AttemptOutcome::Success),
            Self::Failed | Self::Permanent => Some(AttemptOutcome::Failed),
            Self::Timeout => Some(AttemptOutcome::Timeout),
            Self::Canceled => Some(AttemptOutcome::Canceled),
            Self::Panic => Some(AttemptOutcome::Panic),
            Self::Unknown => Some(AttemptOutcome::OutcomeUnknown),
            Self::Rejected | Self::Stale | Self::Shutdown => None,
        }
    }
}
