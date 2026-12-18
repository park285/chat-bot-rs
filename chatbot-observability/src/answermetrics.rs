#[cfg(test)]
mod tests;

use std::fmt;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromiseCorrectionStatus {
    Success,
    Unavailable,
    CallError,
    StillPromise,
    Restricted,
}

impl PromiseCorrectionStatus {
    pub const ALL: [Self; 5] = [
        Self::Success,
        Self::Unavailable,
        Self::CallError,
        Self::StillPromise,
        Self::Restricted,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Unavailable => "unavailable",
            Self::CallError => "call_error",
            Self::StillPromise => "still_promise",
            Self::Restricted => "restricted",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeliveryPhase {
    OutputPrepare,
    OutboxStage,
    IrisAdmission,
    IrisConfirmation,
    OutboxMarkDelivered,
}

impl DeliveryPhase {
    pub const ALL: [Self; 5] = [
        Self::OutputPrepare,
        Self::OutboxStage,
        Self::IrisAdmission,
        Self::IrisConfirmation,
        Self::OutboxMarkDelivered,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OutputPrepare => "output_prepare",
            Self::OutboxStage => "outbox_stage",
            Self::IrisAdmission => "iris_admission",
            Self::IrisConfirmation => "iris_confirmation",
            Self::OutboxMarkDelivered => "outbox_mark_delivered",
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FirstProgressOutcome {
    Sent,
    NotTriggered,
    SendFailed,
    Canceled,
    InvalidSourceTime,
}

impl FirstProgressOutcome {
    pub const ALL: [Self; 5] = [
        Self::Sent,
        Self::NotTriggered,
        Self::SendFailed,
        Self::Canceled,
        Self::InvalidSourceTime,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::NotTriggered => "not_triggered",
            Self::SendFailed => "send_failed",
            Self::Canceled => "canceled",
            Self::InvalidSourceTime => "invalid_source_time",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FirstProgressPhase {
    SourceToAdmission,
    InboxWait,
    PreGeneration,
    TimerWait,
    IrisConfirmation,
}

impl FirstProgressPhase {
    pub const ALL: [Self; 5] = [
        Self::SourceToAdmission,
        Self::InboxWait,
        Self::PreGeneration,
        Self::TimerWait,
        Self::IrisConfirmation,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceToAdmission => "source_to_admission",
            Self::InboxWait => "inbox_wait",
            Self::PreGeneration => "pre_generation",
            Self::TimerWait => "timer_wait",
            Self::IrisConfirmation => "iris_confirmation",
        }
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
    PromiseCorrectionStatus,
    DeliveryPhase,
    FirstProgressOutcome,
    FirstProgressPhase
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromiseCorrectionObservation {
    pub status: PromiseCorrectionStatus,
    pub called: bool,
    pub duration: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstProgressPhaseObservation {
    pub phase: FirstProgressPhase,
    pub duration: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstProgressObservation {
    pub outcome: FirstProgressOutcome,
    pub e2e_duration: Duration,
    pub phases: Vec<FirstProgressPhaseObservation>,
}
