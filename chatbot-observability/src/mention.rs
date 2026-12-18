use std::sync::atomic::{AtomicU64, Ordering};

use super::Metrics;
use super::family::{CounterVec, Histogram};
use super::text::{self, Family};
use chatbot_platform::mention_digest::{
    AdmissionMetrics, ClaimResult, DeliveryMetrics, MAX_CLAIM_ITEMS, PolicyPhase, PolicyScope,
    RecordResult, RepositoryMetrics, Resolution, SendResult,
};

const ITEM_BUCKETS: [f64; 6] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0];

const ITEMS: Family = Family::histogram(
    "chat_bot_mention_digest_items",
    "Number of mention inbox items rendered into a digest.",
);
const PENDING: Family = Family::gauge(
    "chat_bot_mention_digest_pending",
    "Current bounded snapshot of pending mention inbox items.",
);

pub struct Mention {
    record: CounterVec<(RecordResult,)>,
    resolve: CounterVec<(Resolution,)>,
    claim: CounterVec<(ClaimResult,)>,
    send: CounterVec<(SendResult,)>,
    policy_block: CounterVec<(PolicyPhase, PolicyScope)>,
    items: Histogram,
    pending: AtomicU64,
}

impl Default for Mention {
    fn default() -> Self {
        Self {
            record: CounterVec::new(
                "chat_bot_mention_inbox_record_total",
                "Mention inbox admission records by bounded result.",
            ),
            resolve: CounterVec::new(
                "chat_bot_mention_inbox_resolve_total",
                "Mention inbox terminal item transitions by bounded reason.",
            ),
            claim: CounterVec::new(
                "chat_bot_mention_digest_claim_total",
                "Mention digest claim decisions by bounded result.",
            ),
            send: CounterVec::new(
                "chat_bot_mention_digest_send_total",
                "Mention digest send outcomes by bounded result.",
            ),
            policy_block: CounterVec::new(
                "chat_bot_mention_inbox_policy_block_total",
                "Mention inbox access-policy blocks by bounded phase and scope.",
            ),
            items: Histogram::new(&ITEM_BUCKETS),
            pending: AtomicU64::new(0),
        }
    }
}

impl Mention {
    fn resolve(&self, reason: Resolution, count: usize) {
        if let Some(count) = positive(count) {
            self.resolve.add((reason,), count);
        }
    }

    pub fn write(&self, out: &mut String) {
        self.record.write(out);
        self.resolve.write(out);
        self.claim.write(out);
        self.send.write(out);
        self.policy_block.write(out);
        self.items.write(out, &ITEMS);
        let pending = self.pending.load(Ordering::Relaxed).to_string();
        text::gauge(out, &PENDING, &pending);
    }
}

fn positive(count: usize) -> Option<u64> {
    u64::try_from(count).ok().filter(|count| *count > 0)
}

impl AdmissionMetrics for Metrics {
    fn observe_mention_inbox_record(&self, result: RecordResult, count: usize) {
        if let Some(count) = positive(count) {
            self.mention.record.add((result,), count);
        }
    }

    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize) {
        self.mention.resolve(reason, count);
    }

    fn observe_mention_digest_claim(&self, result: ClaimResult) {
        self.mention.claim.add((result,), 1);
    }

    fn observe_mention_inbox_policy_block(
        &self,
        phase: PolicyPhase,
        scope: PolicyScope,
        count: usize,
    ) {
        if let Some(count) = positive(count) {
            self.mention.policy_block.add((phase, scope), count);
        }
    }
}

impl RepositoryMetrics for Metrics {
    fn observe_mention_inbox_resolve(&self, reason: Resolution, count: usize) {
        self.mention.resolve(reason, count);
    }

    fn set_mention_digest_pending(&self, count: usize) {
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        self.mention.pending.store(count, Ordering::Relaxed);
    }
}

impl DeliveryMetrics for Metrics {
    fn observe_mention_digest_send(&self, result: SendResult) {
        self.mention.send.add((result,), 1);
    }

    fn observe_mention_digest_items(&self, count: usize) {
        if (1..=MAX_CLAIM_ITEMS).contains(&count) {
            self.mention
                .items
                .observe(f64::from(u32::try_from(count).unwrap_or(u32::MAX)));
        }
    }

    fn observe_mention_inbox_policy_block(
        &self,
        phase: PolicyPhase,
        scope: PolicyScope,
        count: usize,
    ) {
        AdmissionMetrics::observe_mention_inbox_policy_block(self, phase, scope, count);
    }
}
