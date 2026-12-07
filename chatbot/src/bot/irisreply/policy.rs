use std::time::Duration;

use thiserror::Error;

use super::failure::DeliveryError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    max_attempts: u32,
    base_delay: Duration,
    max_delay: Duration,
}

impl RetryPolicy {
    pub const DEFAULT: Self = Self::new(7, Duration::from_millis(200), Duration::from_secs(5));

    pub const fn new(max_attempts: u32, base_delay: Duration, max_delay: Duration) -> Self {
        Self {
            max_attempts: if max_attempts == 0 { 1 } else { max_attempts },
            base_delay,
            max_delay: if max_delay.as_nanos() < base_delay.as_nanos() {
                base_delay
            } else {
                max_delay
            },
        }
    }

    pub const fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    pub fn delay(&self, attempt: u32, retry_after: Duration) -> Duration {
        let computed = 2_u32.checked_pow(attempt).map_or(Duration::MAX, |factor| {
            self.base_delay.saturating_mul(factor)
        });
        computed.max(retry_after).min(self.max_delay)
    }

    pub(super) fn backoff(&self, attempt: u32, error: &DeliveryError) -> Option<Duration> {
        (error.is_retryable() && attempt.saturating_add(1) < self.max_attempts)
            .then(|| self.delay(attempt, error.retry_after()))
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("iris reply status poll interval and timeout must be > 0")]
pub struct InvalidPollPolicy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollPolicy {
    interval: Duration,
    timeout: Duration,
}

impl PollPolicy {
    pub const TEXT: Self = Self {
        interval: Duration::from_millis(100),
        timeout: Duration::from_secs(12),
    };
    pub const IMAGE: Self = Self {
        interval: Duration::from_millis(300),
        timeout: Duration::from_secs(12),
    };

    pub const fn new(interval: Duration, timeout: Duration) -> Result<Self, InvalidPollPolicy> {
        if interval.is_zero() || timeout.is_zero() {
            return Err(InvalidPollPolicy);
        }
        Ok(Self { interval, timeout })
    }

    pub const fn interval(&self) -> Duration {
        self.interval
    }

    pub const fn timeout(&self) -> Duration {
        self.timeout
    }
}
