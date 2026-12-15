#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use crate::platform::observability::answermetrics::DeliveryPhase;

pub trait Observer: Send + Sync {
    fn observe_answer_post_generation(&self, total: Duration);

    fn observe_answer_delivery_phase(&self, phase: DeliveryPhase, duration: Duration);
}

type PhaseTotals = [Option<Duration>; DeliveryPhase::ALL.len()];

#[derive(Default)]
struct Totals {
    phases: PhaseTotals,
    finished: bool,
}

pub struct Tracker {
    observer: Arc<dyn Observer>,
    started_at: Instant,
    totals: Mutex<Totals>,
}

impl Tracker {
    pub fn start(observer: Arc<dyn Observer>) -> Self {
        Self {
            observer,
            started_at: Instant::now(),
            totals: Mutex::default(),
        }
    }

    pub fn add(&self, phase: DeliveryPhase, duration: Duration) {
        let mut totals = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
        if totals.finished {
            return;
        }
        let slot = &mut totals.phases[phase.index()];
        *slot = Some(slot.unwrap_or_default().saturating_add(duration));
    }

    pub fn since(&self, phase: DeliveryPhase, started_at: Instant) {
        self.add(phase, started_at.elapsed());
    }

    pub fn finish(&self) {
        let phases = {
            let mut totals = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
            if totals.finished {
                return;
            }
            totals.finished = true;
            totals.phases
        };
        self.observer
            .observe_answer_post_generation(self.started_at.elapsed());
        for (phase, duration) in DeliveryPhase::ALL.into_iter().zip(phases) {
            if let Some(duration) = duration {
                self.observer.observe_answer_delivery_phase(phase, duration);
            }
        }
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.finish();
    }
}
