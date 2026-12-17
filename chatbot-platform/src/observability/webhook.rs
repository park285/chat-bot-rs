use std::array;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::Metrics;
use super::family::Histogram;
use super::text::{self, Family};

const BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0,
];

const HANDLER: Family = Family::histogram(
    "chat_bot_webhook_handler_duration_seconds",
    "Webhook durable admission duration in seconds.",
);
const DECODE: Family = Family::histogram(
    "chat_bot_webhook_decode_latency_seconds",
    "Webhook request JSON decode latency in seconds.",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Counter {
    Requests,
    Unauthorized,
    BadRequest,
    Duplicates,
    EnqueueFailures,
    Accepted,
}

impl Counter {
    const ALL: [Self; 6] = [
        Self::Requests,
        Self::Unauthorized,
        Self::BadRequest,
        Self::Duplicates,
        Self::EnqueueFailures,
        Self::Accepted,
    ];

    const fn family(self) -> Family {
        match self {
            Self::Requests => Family::counter(
                "chat_bot_webhook_requests_total",
                "Total number of inbound webhook requests.",
            ),
            Self::Unauthorized => Family::counter(
                "chat_bot_webhook_unauthorized_total",
                "Total number of webhook requests rejected due to token mismatch.",
            ),
            Self::BadRequest => Family::counter(
                "chat_bot_webhook_bad_request_total",
                "Total number of webhook requests rejected due to invalid JSON.",
            ),
            Self::Duplicates => Family::counter(
                "chat_bot_webhook_duplicates_total",
                "Total number of duplicate webhook requests short-circuited by deduplication.",
            ),
            Self::EnqueueFailures => Family::counter(
                "chat_bot_webhook_enqueue_failures_total",
                "Total number of webhook requests rejected because durable admission failed.",
            ),
            Self::Accepted => Family::counter(
                "chat_bot_webhook_accepted_total",
                "Total number of webhook requests accepted for asynchronous processing.",
            ),
        }
    }
}

pub(super) struct Webhook {
    counters: [AtomicU64; Counter::ALL.len()],
    handler_duration: Histogram,
    decode_latency: Histogram,
}

impl Default for Webhook {
    fn default() -> Self {
        Self {
            counters: array::from_fn(|_| AtomicU64::new(0)),
            handler_duration: Histogram::new(&BUCKETS),
            decode_latency: Histogram::new(&BUCKETS),
        }
    }
}

impl Webhook {
    fn add(&self, counter: Counter) {
        self.counters[counter as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn write(&self, out: &mut String) {
        let values: [u64; Counter::ALL.len()] =
            array::from_fn(|index| self.counters[index].load(Ordering::Relaxed));
        for (counter, value) in Counter::ALL.into_iter().zip(values) {
            text::counter(out, &counter.family(), value);
        }
        self.handler_duration.write(out, &HANDLER);
        self.decode_latency.write(out, &DECODE);
    }
}

pub struct WebhookObserver(pub Arc<Metrics>);

impl iris_client::webhook::Metrics for WebhookObserver {
    fn observe_request(&self) {
        self.0.webhook.add(Counter::Requests);
    }

    fn observe_unauthorized(&self) {
        self.0.webhook.add(Counter::Unauthorized);
    }

    fn observe_bad_request(&self) {
        self.0.webhook.add(Counter::BadRequest);
    }

    fn observe_duplicate(&self) {
        self.0.webhook.add(Counter::Duplicates);
    }

    fn observe_enqueue_failure(&self) {
        self.0.webhook.add(Counter::EnqueueFailures);
    }

    fn observe_accepted(&self) {
        self.0.webhook.add(Counter::Accepted);
    }

    fn observe_decode_latency(&self, elapsed: Duration) {
        self.0.webhook.decode_latency.observe(elapsed.as_secs_f64());
    }

    fn observe_handler_duration(&self, elapsed: Duration) {
        self.0
            .webhook
            .handler_duration
            .observe(elapsed.as_secs_f64());
    }
}
