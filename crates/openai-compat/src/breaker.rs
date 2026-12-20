#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::time::Instant;

use chatbot_provider::ai::attempt::Abandonment;
use chatbot_provider::config::Breaker as Settings;

const RETAINED_PROBE_CYCLES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    Open,
    HalfOpen,
}

impl State {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open => "open",
            Self::HalfOpen => "half_open",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Success,
    Excluded,
    Failure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejected;

#[derive(Debug)]
pub struct Breaker {
    name: &'static str,
    settings: Settings,
    inner: Mutex<Inner>,
}

#[derive(Debug)]
struct Inner {
    state: State,
    consecutive_failures: u32,
    failed_probe_watermark: u64,
    generation: u64,
    next_permit: u64,
    half_open: BTreeSet<u64>,
    retained: BTreeSet<u64>,
    opened_at: Instant,
    half_opened_at: Instant,
    last_reset_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token {
    generation: u64,
    permit: u64,
}

#[derive(Debug)]
pub struct Permit<'a> {
    breaker: &'a Breaker,
    token: Token,
    settled: bool,
    abandonment: Abandonment,
}

impl Breaker {
    pub fn new(name: &'static str, settings: Settings) -> Self {
        let now = Instant::now();
        Self {
            name,
            settings,
            inner: Mutex::new(Inner {
                state: State::Closed,
                consecutive_failures: 0,
                failed_probe_watermark: 0,
                generation: 1,
                next_permit: 0,
                half_open: BTreeSet::new(),
                retained: BTreeSet::new(),
                opened_at: now,
                half_opened_at: now,
                last_reset_at: now,
            }),
        }
    }

    pub fn admit(&self, abandonment: Abandonment) -> Result<Permit<'_>, Rejected> {
        let token = self.lock().admit(self, Instant::now())?;
        Ok(Permit {
            breaker: self,
            token,
            settled: false,
            abandonment,
        })
    }

    fn settle(&self, token: Token, verdict: Verdict) {
        self.lock().settle(self, token, verdict);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retained_capacity(&self) -> usize {
        usize::try_from(self.settings.half_open_max_requests.max(1))
            .unwrap_or(usize::MAX)
            .saturating_mul(RETAINED_PROBE_CYCLES)
    }

    fn half_open_limit(&self) -> usize {
        usize::try_from(self.settings.half_open_max_requests).unwrap_or(usize::MAX)
    }
}

impl Permit<'_> {
    pub fn settle(mut self, verdict: Verdict) {
        self.settled = true;
        self.breaker.settle(self.token, verdict);
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if !self.settled {
            let verdict = if self.abandonment.header_timed_out() {
                Verdict::Failure
            } else {
                Verdict::Excluded
            };
            self.breaker.settle(self.token, verdict);
        }
    }
}

impl Inner {
    fn admit(&mut self, breaker: &Breaker, now: Instant) -> Result<Token, Rejected> {
        self.reset_counts(breaker, now);
        if self.state == State::Open {
            if now.saturating_duration_since(self.opened_at) < breaker.settings.open_timeout {
                return Err(Rejected);
            }
            self.transition(breaker, State::HalfOpen);
            self.half_opened_at = now;
        }
        if self.state == State::HalfOpen {
            return self.admit_probe(breaker, now);
        }
        Ok(Token {
            generation: self.generation,
            permit: 0,
        })
    }

    fn admit_probe(&mut self, breaker: &Breaker, now: Instant) -> Result<Token, Rejected> {
        if self.half_open.len() >= breaker.half_open_limit() {
            let open_timeout = breaker.settings.open_timeout;
            if !open_timeout.is_zero()
                && now.saturating_duration_since(self.half_opened_at) >= open_timeout
            {
                self.opened_at = now;
                self.retain_outstanding_probes(breaker.retained_capacity());
                self.transition(breaker, State::Open);
            }
            return Err(Rejected);
        }
        self.next_permit = self.next_permit.wrapping_add(1).max(1);
        self.half_open.insert(self.next_permit);
        Ok(Token {
            generation: self.generation,
            permit: self.next_permit,
        })
    }

    fn settle(&mut self, breaker: &Breaker, token: Token, verdict: Verdict) {
        if self.release_retained(breaker, token, verdict) || !self.owns(token) {
            return;
        }
        match verdict {
            Verdict::Excluded => {}
            Verdict::Success => {
                self.consecutive_failures = 0;
                self.last_reset_at = Instant::now();
                self.transition(breaker, State::Closed);
            }
            Verdict::Failure => self.fail(breaker, token.permit),
        }
    }

    fn owns(&mut self, token: Token) -> bool {
        if token.generation == 0 || token.generation != self.generation {
            return false;
        }
        if token.permit == 0 {
            return self.state == State::Closed;
        }
        self.state == State::HalfOpen && self.half_open.remove(&token.permit)
    }

    fn fail(&mut self, breaker: &Breaker, permit: u64) {
        self.mark_probe_failed(permit);
        if self.state == State::HalfOpen {
            self.opened_at = Instant::now();
            self.transition(breaker, State::Open);
            return;
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= breaker.settings.failure_count {
            self.opened_at = Instant::now();
            self.transition(breaker, State::Open);
        }
    }

    fn release_retained(&mut self, breaker: &Breaker, token: Token, verdict: Verdict) -> bool {
        if token.permit == 0 || !self.retained.remove(&token.permit) {
            return false;
        }
        match verdict {
            Verdict::Excluded => {}
            Verdict::Failure => self.mark_probe_failed(token.permit),
            Verdict::Success => {
                if token.permit >= self.failed_probe_watermark && self.half_open.is_empty() {
                    self.consecutive_failures = 0;
                    self.last_reset_at = Instant::now();
                    self.transition(breaker, State::Closed);
                }
            }
        }
        true
    }

    fn retain_outstanding_probes(&mut self, capacity: usize) {
        self.retained.extend(self.half_open.iter().copied());
        while self.retained.len() > capacity {
            self.retained.pop_first();
        }
    }

    fn mark_probe_failed(&mut self, permit: u64) {
        self.failed_probe_watermark = self.failed_probe_watermark.max(permit);
    }

    fn reset_counts(&mut self, breaker: &Breaker, now: Instant) {
        let interval = breaker.settings.interval;
        if self.state != State::Closed || interval.is_zero() {
            return;
        }
        if now.saturating_duration_since(self.last_reset_at) >= interval {
            self.consecutive_failures = 0;
            self.last_reset_at = now;
        }
    }

    fn transition(&mut self, breaker: &Breaker, next: State) {
        if self.state == next {
            return;
        }
        let previous = self.state;
        self.state = next;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.half_open.clear();
        if next == State::Closed {
            self.retained.clear();
            self.failed_probe_watermark = 0;
        }
        tracing::warn!(
            breaker = breaker.name,
            from = previous.as_str(),
            to = next.as_str(),
            "openaicompat_breaker_state_changed"
        );
    }
}
