use std::array;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};

use super::family::{self, Histogram};
use super::labels::AttemptOutcome;
use super::text::{self, Family};
use crate::platform::analytics::Provider;
use crate::platform::analytics::attempt::{Attempt, Ended};

pub const MAX_OPERATIONS: usize = 16;
pub const MAX_OPERATION_BYTES: usize = 32;

const FIRST_EVENT_BUCKETS: [f64; 12] = [
    0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0,
];
const PROVIDERS: [Provider; 6] = [
    Provider::OpenAi,
    Provider::Vertex,
    Provider::GeminiApi,
    Provider::Anthropic,
    Provider::AnthropicCompatible,
    Provider::Chatbot,
];
const HEDGES: [bool; 2] = [false, true];
const OUTCOMES: [AttemptOutcome; 4] = [
    AttemptOutcome::Succeeded,
    AttemptOutcome::Failed,
    AttemptOutcome::HeaderTimeout,
    AttemptOutcome::Canceled,
];
const CELLS: usize = PROVIDERS.len() * OUTCOMES.len() * HEDGES.len();

const ATTEMPTS: Family = Family::counter(
    "chat_bot_llm_attempts_total",
    "LLM provider call attempts by bounded provider, operation, terminal outcome and hedge flag.",
);
const FIRST_EVENT: Family = Family::histogram(
    "chat_bot_llm_attempt_first_event_seconds",
    "Latency from LLM provider attempt start until its first streamed event, by bounded provider and operation.",
);

const fn outcome_of(ended: Ended) -> AttemptOutcome {
    match ended {
        Ended::Succeeded => AttemptOutcome::Succeeded,
        Ended::Failed | Ended::Deadline => AttemptOutcome::Failed,
        Ended::HeaderTimeout => AttemptOutcome::HeaderTimeout,
        Ended::Canceled => AttemptOutcome::Canceled,
    }
}

const fn provider_index(provider: Provider) -> usize {
    match provider {
        Provider::OpenAi => 0,
        Provider::Vertex => 1,
        Provider::GeminiApi => 2,
        Provider::Anthropic => 3,
        Provider::AnthropicCompatible => 4,
        Provider::Chatbot => 5,
    }
}

fn cell(provider: usize, outcome: AttemptOutcome, hedge: bool) -> usize {
    (provider * OUTCOMES.len() + outcome as usize) * HEDGES.len() + usize::from(hedge)
}

const fn cell_labels(index: usize) -> (Provider, AttemptOutcome, bool) {
    let hedge = HEDGES[index % HEDGES.len()];
    let rest = index / HEDGES.len();
    (
        PROVIDERS[rest / OUTCOMES.len()],
        OUTCOMES[rest % OUTCOMES.len()],
        hedge,
    )
}

pub fn bounded_operation(operation: &str) -> bool {
    (1..=MAX_OPERATION_BYTES).contains(&operation.len())
        && operation
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

struct Operation {
    name: &'static str,
    attempts: [AtomicU64; CELLS],
    first_event: [Histogram; PROVIDERS.len()],
}

impl Operation {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            attempts: array::from_fn(|_| AtomicU64::new(0)),
            first_event: array::from_fn(|_| Histogram::new(&FIRST_EVENT_BUCKETS)),
        }
    }

    fn record(&self, attempt: &Attempt) {
        let provider = provider_index(attempt.label.provider);
        self.attempts[cell(provider, outcome_of(attempt.ended), attempt.hedge)]
            .fetch_add(1, Ordering::Relaxed);
        if let Some(first_event) = attempt.first_event {
            self.first_event[provider].observe(first_event.as_secs_f64());
        }
    }
}

#[derive(Default)]
pub(super) struct Attempts {
    operations: RwLock<Vec<Operation>>,
    dropped: AtomicU64,
    dropped_first_events: AtomicU64,
}

impl Attempts {
    pub fn observe(&self, attempt: &Attempt) {
        let name = attempt.label.operation;
        {
            let operations = self
                .operations
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(operation) = operations.iter().find(|operation| operation.name == name) {
                operation.record(attempt);
                return;
            }
            if operations.len() >= MAX_OPERATIONS || !bounded_operation(name) {
                drop(operations);
                self.drop_attempt(attempt);
                return;
            }
        }
        let mut operations = self
            .operations
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(operation) = operations.iter().find(|operation| operation.name == name) {
            operation.record(attempt);
        } else if operations.len() < MAX_OPERATIONS && bounded_operation(name) {
            let operation = Operation::new(name);
            operation.record(attempt);
            operations.push(operation);
        } else {
            drop(operations);
            self.drop_attempt(attempt);
        }
    }

    fn drop_attempt(&self, attempt: &Attempt) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        if attempt.first_event.is_some() {
            self.dropped_first_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn write(&self, out: &mut String) {
        let operations = self
            .operations
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        write_attempts(out, &operations);
        family::dropped(out, ATTEMPTS.name, self.dropped.load(Ordering::Relaxed));
        write_first_events(out, &operations);
        family::dropped(
            out,
            FIRST_EVENT.name,
            self.dropped_first_events.load(Ordering::Relaxed),
        );
    }
}

fn sorted<T>(mut rows: Vec<(String, String, T)>) -> Vec<(String, String, T)> {
    rows.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    rows
}

fn series(pairs: &[(&str, &str)]) -> (String, String) {
    (family::canonical_key(pairs), text::labels(pairs))
}

fn attempt_series(operation: &str, index: usize) -> (String, String) {
    let (provider, outcome, hedge) = cell_labels(index);
    series(&[
        ("hedge", if hedge { "true" } else { "false" }),
        ("operation", operation),
        ("outcome", outcome.as_str()),
        ("provider", provider.as_str()),
    ])
}

fn write_attempts(out: &mut String, operations: &[Operation]) {
    ATTEMPTS.header(out);
    let mut rows = Vec::new();
    for operation in operations {
        for (index, counter) in operation.attempts.iter().enumerate() {
            let count = counter.load(Ordering::Relaxed);
            if count > 0 {
                let (key, labels) = attempt_series(operation.name, index);
                rows.push((key, labels, count));
            }
        }
    }
    for (_, labels, count) in sorted(rows) {
        text::sample(out, ATTEMPTS.name, &labels, &count.to_string());
    }
}

fn write_first_events(out: &mut String, operations: &[Operation]) {
    FIRST_EVENT.header(out);
    let mut rows = Vec::new();
    for operation in operations {
        for (provider, histogram) in PROVIDERS.iter().zip(&operation.first_event) {
            if histogram.count() > 0 {
                let pairs = [
                    ("operation", operation.name),
                    ("provider", provider.as_str()),
                ];
                let (key, labels) = series(&pairs);
                rows.push((key, labels, histogram));
            }
        }
    }
    for (_, labels, histogram) in sorted(rows) {
        histogram.write_series(out, FIRST_EVENT.name, &labels);
    }
}
