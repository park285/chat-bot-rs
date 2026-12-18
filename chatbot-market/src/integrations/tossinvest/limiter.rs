use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use thiserror::Error;

use reqwest::StatusCode;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use tokio::time::{Instant, sleep};

use super::operation::ApiGroup;

pub(super) const MAX_COOLDOWN: Duration = Duration::from_hours(1);
pub(super) const MAX_WAIT: Duration = Duration::from_secs(60);
const DEFAULT_RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("rate limit cooldown of {wait:?} exceeds the {MAX_WAIT:?} wait budget")]
pub struct Throttled {
    pub wait: Duration,
}

#[derive(Debug)]
pub(super) struct Limiter {
    pub(super) interval: Duration,
    next: Mutex<Instant>,
}

impl Limiter {
    pub(super) fn per_second(requests: u32) -> Self {
        let nanos = 1_000_000_000_u64.div_ceil(u64::from(requests.max(1)));
        Self {
            interval: Duration::from_nanos(nanos),
            next: Mutex::new(Instant::now()),
        }
    }

    pub(super) async fn acquire(&self) -> Result<(), Throttled> {
        while let Some(delay) = self.claim()? {
            sleep(delay).await;
        }
        Ok(())
    }

    fn claim(&self) -> Result<Option<Duration>, Throttled> {
        let now = Instant::now();
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        if *next <= now {
            *next = now + self.interval;
            return Ok(None);
        }
        let wait = *next - now;
        if wait > MAX_WAIT {
            return Err(Throttled { wait });
        }
        Ok(Some(wait))
    }

    pub(super) fn observe(&self, status: StatusCode, headers: &HeaderMap) {
        let Some(cooldown) = cooldown(status, headers) else {
            return;
        };
        let until = Instant::now() + cooldown;
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        if until > *next {
            *next = until;
        }
    }
}

#[derive(Debug)]
pub(super) struct Limiters([Limiter; 6]);

impl Limiters {
    pub(super) fn official() -> Self {
        Self(ApiGroup::ALL.map(|group| Limiter::per_second(group.requests_per_second())))
    }

    pub(super) const fn get(&self, group: ApiGroup) -> &Limiter {
        &self.0[group.index()]
    }
}

fn cooldown(status: StatusCode, headers: &HeaderMap) -> Option<Duration> {
    let mut cooldown = header_seconds(headers, RETRY_AFTER.as_str());
    if header_text(headers, "x-ratelimit-remaining").is_some_and(|value| value.trim() == "0") {
        cooldown = cooldown.max(header_seconds(headers, "x-ratelimit-reset"));
    }
    if status == StatusCode::TOO_MANY_REQUESTS && cooldown.is_zero() {
        cooldown = DEFAULT_RATE_LIMIT_COOLDOWN;
    }
    (!cooldown.is_zero()).then_some(cooldown)
}

pub(super) fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

pub(super) fn header_seconds(headers: &HeaderMap, name: &str) -> Duration {
    header_text(headers, name).map_or(Duration::ZERO, positive_seconds)
}

fn positive_seconds(value: &str) -> Duration {
    match value.trim().parse::<i64>() {
        Ok(seconds) if seconds > 0 => Duration::from_secs(seconds.unsigned_abs()).min(MAX_COOLDOWN),
        _ => Duration::ZERO,
    }
}
