mod notifier;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_observability::answermetrics::{
    FirstProgressObservation, FirstProgressOutcome, FirstProgressPhase,
    FirstProgressPhaseObservation,
};

pub use notifier::{Notices, sending_notice};

use chatbot_features::types::MessageContext;

pub const MAX_FIRST_PROGRESS_SOURCE_AGE: Duration = Duration::from_hours(24);
pub const FIRST_PROGRESS_TOLERANCE: Duration = Duration::from_millis(1100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoticeTimes {
    pub notifier_started: SystemTime,
    pub timer_fired: SystemTime,
    pub confirmed: SystemTime,
}

pub const fn outcome(outcome: FirstProgressOutcome) -> FirstProgressObservation {
    FirstProgressObservation {
        outcome,
        e2e_duration: Duration::ZERO,
        phases: Vec::new(),
    }
}

pub fn sent_observation(context: &MessageContext, times: NoticeTimes) -> FirstProgressObservation {
    measured(context, times).unwrap_or_else(|| outcome(FirstProgressOutcome::InvalidSourceTime))
}

fn measured(context: &MessageContext, times: NoticeTimes) -> Option<FirstProgressObservation> {
    let source_ms = context.source_created_at_ms?.get();
    let source = UNIX_EPOCH.checked_add(Duration::from_millis(source_ms))?;
    let admitted = context.inbox_admitted_at?;
    let started = context.processing_started_at?;
    let points = [
        (FirstProgressPhase::SourceToAdmission, source, admitted),
        (FirstProgressPhase::InboxWait, admitted, started),
        (
            FirstProgressPhase::PreGeneration,
            started,
            times.notifier_started,
        ),
        (
            FirstProgressPhase::TimerWait,
            times.notifier_started,
            times.timer_fired,
        ),
        (
            FirstProgressPhase::IrisConfirmation,
            times.timer_fired,
            times.confirmed,
        ),
    ];
    let total = times.confirmed.duration_since(source).ok()?;
    if total > MAX_FIRST_PROGRESS_SOURCE_AGE {
        return None;
    }
    let ceiling = total.checked_add(FIRST_PROGRESS_TOLERANCE)?;
    let mut phases = Vec::with_capacity(points.len());
    let mut sum = Duration::ZERO;
    for (phase, from, to) in points {
        let duration = to
            .duration_since(from)
            .ok()
            .filter(|duration| *duration <= ceiling)?;
        sum = sum.checked_add(duration)?;
        phases.push(FirstProgressPhaseObservation { phase, duration });
    }
    if sum.abs_diff(total) > FIRST_PROGRESS_TOLERANCE {
        return None;
    }
    Some(FirstProgressObservation {
        outcome: FirstProgressOutcome::Sent,
        e2e_duration: total,
        phases,
    })
}
