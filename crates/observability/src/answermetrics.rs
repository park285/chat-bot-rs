#[cfg(test)]
mod tests;

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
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
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, strum::Display, strum::IntoStaticStr,
)]
#[strum(const_into_str, serialize_all = "snake_case")]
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

    pub const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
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
}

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
