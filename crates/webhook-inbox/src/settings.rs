use std::time::Duration;

use chatbot_provider::config;
use thiserror::Error;

use chatbot_state::storage::webhook_inbox::InboxPolicy;

const MAX_MAINTENANCE_BATCH_SIZE: usize = 1000;
const MAX_MAINTENANCE_BATCHES: usize = 10;
const RETRY_CEILING_SHIFT: u32 = 8;
const MAX_DOUBLINGS: i64 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub workers: usize,
    pub queue_size: usize,
    pub job_timeout: Duration,
    pub max_queue_age: Duration,
    pub cleanup_timeout: Duration,
    pub finalize_concurrency: usize,
    pub finalize_capacity: usize,
    pub poll_interval: Duration,
    pub claim_batch_size: usize,
    pub retry_base_delay: Duration,
    pub max_attempts: u32,
    pub prune_interval: Duration,
    pub prune_batch_size: usize,
    pub prune_max_batches: usize,
    pub admit_timeout: Duration,
}

impl From<&config::Inbox> for Settings {
    fn from(inbox: &config::Inbox) -> Self {
        Self {
            workers: inbox.workers,
            queue_size: inbox.prefetch_capacity,
            job_timeout: inbox.attempt_timeout,
            max_queue_age: inbox.max_queue_age,
            cleanup_timeout: inbox.cleanup_timeout,
            finalize_concurrency: inbox.finalize_concurrency,
            finalize_capacity: inbox.finalize_capacity,
            poll_interval: inbox.poll_interval,
            claim_batch_size: inbox.claim_batch_size,
            retry_base_delay: inbox.retry_base_delay,
            max_attempts: inbox.max_attempts,
            prune_interval: inbox.prune_interval,
            prune_batch_size: inbox.prune_batch_size,
            prune_max_batches: inbox.prune_max_batches,
            admit_timeout: inbox.admit_timeout,
        }
    }
}

impl Settings {
    pub fn retry_delay(&self, attempts: i64) -> Duration {
        let base = i64::try_from(self.retry_base_delay.as_nanos()).unwrap_or(i64::MAX);
        if base <= 0 {
            return Duration::ZERO;
        }
        let ceiling = base << RETRY_CEILING_SHIFT;
        let doublings = attempts.saturating_sub(1).clamp(0, MAX_DOUBLINGS);
        let delay = (0..doublings).fold(base, |delay, _| double(delay, ceiling));
        let delay = if ceiling > 0 {
            delay.min(ceiling)
        } else {
            delay
        };
        Duration::from_nanos(delay.unsigned_abs())
    }

    pub(super) fn validate(&self, policy: InboxPolicy) -> Result<(), StartError> {
        let problems = self.problems(policy);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(StartError { problems })
        }
    }

    fn problems(&self, policy: InboxPolicy) -> Vec<&'static str> {
        let envelope = self
            .max_queue_age
            .saturating_add(self.job_timeout)
            .saturating_add(self.cleanup_timeout)
            .saturating_add(self.cleanup_timeout);
        [
            (self.workers == 0, "workers must be >= 1"),
            (self.queue_size == 0, "queue size must be >= 1"),
            (self.job_timeout.is_zero(), "job timeout must be > 0"),
            (self.max_queue_age.is_zero(), "max queue age must be > 0"),
            (
                self.cleanup_timeout.is_zero(),
                "cleanup timeout must be > 0",
            ),
            (
                self.finalize_concurrency == 0,
                "finalize concurrency must be >= 1",
            ),
            (
                self.finalize_capacity < self.finalize_concurrency,
                "finalize capacity must be >= finalize concurrency",
            ),
            (self.poll_interval.is_zero(), "poll interval must be > 0"),
            (self.claim_batch_size == 0, "claim batch size must be >= 1"),
            (
                policy.lease <= envelope,
                "processing lease must exceed max queue age plus job timeout and twice the cleanup timeout",
            ),
            (
                self.retry_base_delay.is_zero(),
                "retry base delay must be > 0",
            ),
            (self.max_attempts == 0, "max attempts must be >= 1"),
            (
                policy.terminal_retention.is_zero(),
                "terminal retention must be > 0",
            ),
            (self.prune_interval.is_zero(), "prune interval must be > 0"),
            (
                !(1..=MAX_MAINTENANCE_BATCH_SIZE).contains(&self.prune_batch_size),
                "maintenance batch size must be between 1 and 1000",
            ),
            (
                !(1..=MAX_MAINTENANCE_BATCHES).contains(&self.prune_max_batches),
                "maintenance max batches must be between 1 and 10",
            ),
        ]
        .into_iter()
        .filter_map(|(invalid, problem)| invalid.then_some(problem))
        .collect()
    }
}

const fn double(current: i64, ceiling: i64) -> i64 {
    if ceiling > 0 && current > ceiling / 2 {
        ceiling
    } else if current > i64::MAX / 2 {
        i64::MAX
    } else {
        current * 2
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error(
    "validate webhook inbox runtime config: invalid webhook inbox runtime config: {}",
    self.problems.join("\n")
)]
pub struct StartError {
    problems: Vec<&'static str>,
}

impl StartError {
    pub fn problems(&self) -> &[&'static str] {
        &self.problems
    }
}
