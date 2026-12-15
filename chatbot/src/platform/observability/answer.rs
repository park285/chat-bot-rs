use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::Metrics;
use super::answermetrics::{
    DeliveryPhase, FirstProgressObservation, FirstProgressOutcome, FirstProgressPhase,
    PromiseCorrectionObservation, PromiseCorrectionStatus,
};
use super::family::{CounterVec, Histogram, HistogramVec};
use super::labels::{ArtifactFormat, ArtifactStatus};
use super::text::{self, Family};
use crate::platform::observability::deliverylatency::Observer;

const ANSWER_BUCKETS: [f64; 9] = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0];
const FIRST_PROGRESS_BUCKETS: [f64; 18] = [
    0.5, 1.0, 2.0, 3.0, 5.0, 7.5, 9.0, 10.0, 10.5, 11.0, 12.0, 13.0, 15.0, 20.0, 30.0, 45.0, 60.0,
    90.0,
];

const CORRECTION_CALLS: Family = Family::counter(
    "chat_bot_answer_promise_correction_calls_total",
    "Tool-free promise-only answer correction calls.",
);
const CORRECTION_DURATION: Family = Family::histogram(
    "chat_bot_answer_promise_correction_duration_seconds",
    "Latency of tool-free promise-only answer correction calls.",
);
const POST_GENERATION: Family = Family::histogram(
    "chat_bot_answer_post_generation_duration_seconds",
    "Latency from validated answer generation through durable outbox delivery.",
);
const FIRST_PROGRESS_E2E: Family = Family::histogram(
    "chat_bot_question_first_progress_e2e_duration_seconds",
    "Latency from Kakao source timestamp through confirmed first progress reply, excluding final LLM completion.",
);

pub(super) struct Answer {
    correction_calls: AtomicU64,
    correction_duration: Histogram,
    correction_terminal: CounterVec<(PromiseCorrectionStatus,)>,
    post_generation: Histogram,
    delivery_phase: HistogramVec<(DeliveryPhase,)>,
    first_progress_e2e: Histogram,
    first_progress_phase: HistogramVec<(FirstProgressPhase,)>,
    first_progress: CounterVec<(FirstProgressOutcome,)>,
    artifacts: CounterVec<(ArtifactFormat, ArtifactStatus)>,
}

impl Default for Answer {
    fn default() -> Self {
        Self {
            correction_calls: AtomicU64::new(0),
            correction_duration: Histogram::new(&ANSWER_BUCKETS),
            correction_terminal: CounterVec::new(
                "chat_bot_answer_promise_correction_terminal_total",
                "Promise-only answer correction outcomes by bounded status.",
            ),
            post_generation: Histogram::new(&ANSWER_BUCKETS),
            delivery_phase: HistogramVec::new(
                "chat_bot_answer_delivery_phase_duration_seconds",
                "Post-generation answer delivery duration by fixed phase.",
                &ANSWER_BUCKETS,
            ),
            first_progress_e2e: Histogram::new(&FIRST_PROGRESS_BUCKETS),
            first_progress_phase: HistogramVec::new(
                "chat_bot_question_first_progress_phase_duration_seconds",
                "Question source-to-first-progress duration by fixed non-LLM phase.",
                &FIRST_PROGRESS_BUCKETS,
            ),
            first_progress: CounterVec::new(
                "chat_bot_question_first_progress_total",
                "Question first-progress attempts by bounded terminal outcome.",
            ),
            artifacts: CounterVec::new(
                "chat_bot_answer_artifact_delivery_total",
                "Model-generated artifact delivery outcomes by bounded format and status.",
            ),
        }
    }
}

impl Answer {
    pub fn promise_correction(&self, observation: &PromiseCorrectionObservation) {
        self.correction_terminal.add((observation.status,), 1);
        if observation.called {
            self.correction_calls.fetch_add(1, Ordering::Relaxed);
            self.correction_duration
                .observe(observation.duration.as_secs_f64());
        }
    }

    pub fn first_progress(&self, observation: &FirstProgressObservation) {
        let sent = observation.outcome == FirstProgressOutcome::Sent;
        if sent && !complete_phases(observation) {
            return;
        }
        self.first_progress.add((observation.outcome,), 1);
        if !sent {
            return;
        }
        self.first_progress_e2e
            .observe(observation.e2e_duration.as_secs_f64());
        for phase in &observation.phases {
            self.first_progress_phase
                .observe((phase.phase,), phase.duration.as_secs_f64());
        }
    }

    pub fn artifact(&self, format: ArtifactFormat, status: ArtifactStatus) {
        self.artifacts.add((format, status), 1);
    }

    pub fn write(&self, out: &mut String) {
        text::counter(
            out,
            &CORRECTION_CALLS,
            self.correction_calls.load(Ordering::Relaxed),
        );
        self.correction_duration.write(out, &CORRECTION_DURATION);
        self.correction_terminal.write(out);
        self.post_generation.write(out, &POST_GENERATION);
        self.delivery_phase.write(out);
        self.first_progress_e2e.write(out, &FIRST_PROGRESS_E2E);
        self.first_progress_phase.write(out);
        self.first_progress.write(out);
        self.artifacts.write(out);
    }
}

fn complete_phases(observation: &FirstProgressObservation) -> bool {
    let mut seen = [false; FirstProgressPhase::ALL.len()];
    observation.phases.len() == seen.len()
        && observation.phases.iter().all(|phase| {
            let slot = &mut seen[phase.phase as usize];
            !std::mem::replace(slot, true)
        })
}

impl Observer for Metrics {
    fn observe_answer_post_generation(&self, total: Duration) {
        self.answer.post_generation.observe(total.as_secs_f64());
    }

    fn observe_answer_delivery_phase(&self, phase: DeliveryPhase, duration: Duration) {
        self.answer
            .delivery_phase
            .observe((phase,), duration.as_secs_f64());
    }
}
