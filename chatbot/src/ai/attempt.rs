#[cfg(test)]
mod tests;

use std::error::Error;
use std::fmt;
use std::future::{Future, pending};
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, SystemTime};

use http::HeaderMap;
use http::header::RETRY_AFTER;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};

use super::{provider_status, provider_transport};
use crate::platform::analytics::Outcome;
pub use crate::platform::analytics::attempt::{Attempt, Ended, Label, Observer};

const RETRYABLE_STATUSES: [u16; 6] = [408, 429, 500, 502, 503, 504];
const FIRST_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const LIVE: u8 = 0;
const CUT_AT_HEADERS: u8 = 1;
const CUT_AT_DEADLINE: u8 = 2;

#[derive(Clone, Copy)]
pub struct Policy {
    pub max_attempts: NonZeroU32,
    pub header_timeout: Duration,
    pub hedge_after: Option<Duration>,
    pub observer: Option<&'static dyn Observer>,
}

impl fmt::Debug for Policy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Policy")
            .field("max_attempts", &self.max_attempts)
            .field("header_timeout", &self.header_timeout)
            .field("hedge_after", &self.hedge_after)
            .field("observed", &self.observer.is_some())
            .finish()
    }
}

impl Policy {
    #[must_use]
    pub const fn observed_by(self, observer: &'static dyn Observer) -> Self {
        Self {
            observer: Some(observer),
            ..self
        }
    }

    #[must_use]
    pub const fn without_hedge(self) -> Self {
        Self {
            hedge_after: None,
            ..self
        }
    }

    #[must_use]
    pub const fn single(self) -> Self {
        Self {
            max_attempts: NonZeroU32::MIN,
            hedge_after: None,
            ..self
        }
    }
}

#[derive(Debug)]
pub enum Failed<E> {
    Provider(E),
    HeaderTimeout(Duration),
    Deadline,
}

impl<E: fmt::Display> fmt::Display for Failed<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(_) => formatter.write_str("call provider"),
            Self::HeaderTimeout(after) => {
                write!(
                    formatter,
                    "provider response headers did not arrive within {after:?}"
                )
            }
            Self::Deadline => formatter.write_str("provider call deadline exceeded"),
        }
    }
}

impl<E: Error + 'static> Error for Failed<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Provider(error) => Some(error),
            Self::HeaderTimeout(_) | Self::Deadline => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Progress {
    headers: Option<(Instant, u16)>,
    first_event: Option<Instant>,
}

impl Progress {
    fn refused(self, error: &(dyn Error + 'static)) -> bool {
        self.first_event.is_none()
            && provider_status(error).is_some_and(|status| {
                status.rejected() && self.headers.is_some_and(|(_, code)| code == status.status)
            })
    }
}

pub struct Probe {
    progress: watch::Sender<Progress>,
    cutoff: Arc<AtomicU8>,
}

impl Probe {
    pub(crate) fn refused(&self, error: &(dyn Error + 'static)) -> bool {
        self.progress.borrow().refused(error)
    }

    pub fn headers(&self, status: u16) {
        self.progress.send_if_modified(|progress| {
            let unset = progress.headers.is_none();
            if unset {
                progress.headers = Some((Instant::now(), status));
            }
            unset
        });
    }

    pub fn first_event(&self) {
        self.progress.send_if_modified(|progress| {
            let unset = progress.first_event.is_none();
            if unset {
                progress.first_event = Some(Instant::now());
            }
            unset
        });
    }

    #[must_use]
    pub fn abandonment(&self) -> Abandonment {
        Abandonment(Arc::clone(&self.cutoff))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Abandonment(Arc<AtomicU8>);

impl Abandonment {
    #[must_use]
    pub fn outcome(&self) -> Outcome {
        if self.0.load(Ordering::Acquire) == LIVE {
            Outcome::Canceled
        } else {
            Outcome::Failed
        }
    }

    #[must_use]
    pub fn header_timed_out(&self) -> bool {
        self.0.load(Ordering::Acquire) == CUT_AT_HEADERS
    }
}

pub fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let at = OffsetDateTime::parse(value, &Rfc2822).ok()?;
    Some(SystemTime::from(at).duration_since(now).unwrap_or_default())
}

pub async fn run<T, E, F, Fut>(
    policy: Policy,
    deadline: Instant,
    label: Label,
    start: F,
) -> Result<T, Failed<E>>
where
    F: FnMut(Probe) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: Error + 'static,
{
    let mut runner = Runner {
        policy,
        label,
        start,
        slots: [None, None],
        launched: 0,
        failures: 0,
        hedged: false,
        retry_at: Some(Instant::now()),
        uncertain: None,
    };
    runner.launch(false);
    let result = tokio::select! {
        biased;
        () = sleep_until(deadline) => Err(Failed::Deadline),
        result = runner.drive(deadline) => result,
    };
    if matches!(result, Err(Failed::Deadline)) {
        runner.expire();
    }
    result
}

impl Ended {
    const fn cutoff(self) -> u8 {
        match self {
            Self::HeaderTimeout => CUT_AT_HEADERS,
            Self::Deadline => CUT_AT_DEADLINE,
            Self::Succeeded | Self::Failed | Self::Canceled => LIVE,
        }
    }
}

enum Step<T, E> {
    Progressed,
    HeaderTimeout,
    Done(Result<T, E>),
}

struct Running<Fut> {
    label: Label,
    number: u32,
    hedge: bool,
    started: Instant,
    future: Pin<Box<Fut>>,
    progress: watch::Receiver<Progress>,
    cutoff: Arc<AtomicU8>,
    probe_dropped: bool,
    ended: Ended,
    observer: Option<&'static dyn Observer>,
}

impl<T, E, Fut: Future<Output = Result<T, E>>> Running<Fut> {
    async fn step(&mut self, header_timeout: Duration) -> Step<T, E> {
        let progress = *self.progress.borrow_and_update();
        let watching = progress.first_event.is_none() && !self.probe_dropped;
        let awaiting_headers = progress.headers.is_none();
        tokio::select! {
            biased;
            result = &mut self.future => Step::Done(result),
            changed = self.progress.changed(), if watching => {
                self.probe_dropped = changed.is_err();
                Step::Progressed
            }
            () = sleep_until(self.started + header_timeout), if awaiting_headers => Step::HeaderTimeout,
        }
    }
}

impl<Fut> Running<Fut> {
    fn first_event(&self) -> bool {
        self.progress.borrow().first_event.is_some()
    }
}

impl<Fut> Drop for Running<Fut> {
    fn drop(&mut self) {
        let cutoff = self.ended.cutoff();
        if cutoff != LIVE {
            self.cutoff.store(cutoff, Ordering::Release);
        }
        let attempt = self.report();
        log(&attempt);
        if let Some(observer) = self.observer {
            observer.observe(&attempt);
        }
    }
}

impl<Fut> Running<Fut> {
    fn report(&self) -> Attempt {
        let progress = *self.progress.borrow();
        let since = |at: Instant| at.saturating_duration_since(self.started);
        Attempt {
            label: self.label,
            number: self.number,
            hedge: self.hedge,
            ended: self.ended,
            status: progress.headers.map(|(_, status)| status),
            headers: progress.headers.map(|(at, _)| since(at)),
            first_event: progress.first_event.map(since),
            total: self.started.elapsed(),
        }
    }
}

fn log(attempt: &Attempt) {
    let provider = attempt.label.provider.as_str();
    let operation = attempt.label.operation;
    let outcome = attempt.ended.as_str();
    let headers_ms = attempt.headers.map(millis);
    let first_event_ms = attempt.first_event.map(millis);
    let elapsed_ms = millis(attempt.total);
    let (number, hedge, status) = (attempt.number, attempt.hedge, attempt.status);
    if attempt.ended.cutoff() != LIVE || attempt.ended == Ended::Failed {
        tracing::warn!(
            provider,
            operation,
            attempt = number,
            hedge,
            outcome,
            status,
            headers_ms,
            first_event_ms,
            elapsed_ms,
            "llm_attempt"
        );
    } else {
        tracing::info!(
            provider,
            operation,
            attempt = number,
            hedge,
            outcome,
            status,
            headers_ms,
            first_event_ms,
            elapsed_ms,
            "llm_attempt"
        );
    }
}

struct Runner<F, Fut, E> {
    policy: Policy,
    label: Label,
    start: F,
    slots: [Option<Running<Fut>>; 2],
    launched: u32,
    failures: u32,
    hedged: bool,
    retry_at: Option<Instant>,
    uncertain: Option<Failed<E>>,
}

impl<T, E, F, Fut> Runner<F, Fut, E>
where
    F: FnMut(Probe) -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: Error + 'static,
{
    async fn drive(&mut self, deadline: Instant) -> Result<T, Failed<E>> {
        loop {
            let hedge_at = self.hedge_at();
            let (slot, step) = tokio::select! {
                biased;
                event = self.next_step() => event,
                () = sleep_until(hedge_at.unwrap_or(deadline)), if hedge_at.is_some() => {
                    self.launch(true);
                    continue;
                }
            };
            if let Some(result) = self.apply(slot, step, deadline).await {
                return result;
            }
        }
    }

    async fn next_step(&mut self) -> (usize, Step<T, E>) {
        let header_timeout = self.policy.header_timeout;
        let [first, second] = &mut self.slots;
        tokio::select! {
            step = step_of(first, header_timeout) => (0, step),
            step = step_of(second, header_timeout) => (1, step),
        }
    }

    async fn apply(
        &mut self,
        slot: usize,
        step: Step<T, E>,
        deadline: Instant,
    ) -> Option<Result<T, Failed<E>>> {
        match step {
            Step::Progressed => {
                self.commit(slot);
                None
            }
            Step::Done(Ok(value)) => {
                self.end(slot, Ended::Succeeded);
                Some(Ok(value))
            }
            Step::Done(Err(error)) => {
                let progress = self.slots[slot]
                    .as_ref()
                    .map(|running| *running.progress.borrow());
                self.end(slot, Ended::Failed);
                self.recover(Failed::Provider(error), progress, deadline)
                    .await
            }
            Step::HeaderTimeout => {
                self.end(slot, Ended::HeaderTimeout);
                let failure = Failed::HeaderTimeout(self.policy.header_timeout);
                self.recover(failure, None, deadline).await
            }
        }
    }

    async fn recover(
        &mut self,
        failure: Failed<E>,
        progress: Option<Progress>,
        deadline: Instant,
    ) -> Option<Result<T, Failed<E>>> {
        let (delay, unambiguous) = match (&failure, progress) {
            (Failed::Provider(error), Some(progress)) => (
                retry_delay(error, self.failures, progress),
                progress.refused(error)
                    || provider_transport(error).is_some_and(super::TransportError::unsent),
            ),
            _ => (None, false),
        };
        self.retry_at = self
            .retry_at
            .zip(delay.and_then(|delay| Instant::now().checked_add(delay)))
            .map(|(previous, next)| previous.max(next))
            .filter(|at| *at < deadline && self.launched < self.policy.max_attempts.get());
        let pending = self.slots.iter().any(Option::is_some);
        if !pending && self.retry_at.is_none() {
            let outcome = if unambiguous {
                self.uncertain.take().unwrap_or(failure)
            } else {
                failure
            };
            return Some(Err(outcome));
        }
        if !unambiguous {
            self.uncertain = Some(failure);
        }
        if !pending && let Some(at) = self.retry_at {
            sleep_until(at).await;
            self.launch(false);
        }
        None
    }

    fn launch(&mut self, hedge: bool) {
        let (sender, progress) = watch::channel(Progress::default());
        let cutoff = Arc::new(AtomicU8::new(LIVE));
        self.launched += 1;
        self.hedged |= hedge;
        let running = Running {
            label: self.label,
            number: self.launched,
            hedge,
            started: Instant::now(),
            future: Box::pin((self.start)(Probe {
                progress: sender,
                cutoff: Arc::clone(&cutoff),
            })),
            progress,
            cutoff,
            probe_dropped: false,
            ended: Ended::Canceled,
            observer: self.policy.observer,
        };
        if let Some(free) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(running);
        }
    }

    fn hedge_at(&self) -> Option<Instant> {
        let after = self.policy.hedge_after?;
        let ([Some(running), None] | [None, Some(running)]) = &self.slots else {
            return None;
        };
        let allowed = !self.hedged && self.launched < self.policy.max_attempts.get();
        let progress = running.progress.borrow();
        (allowed && progress.headers.is_none() && progress.first_event.is_none())
            .then(|| running.started + after)
    }
}

impl<F, Fut, E> Runner<F, Fut, E> {
    fn commit(&mut self, slot: usize) {
        if self.slots[slot].as_ref().is_some_and(Running::first_event) {
            self.slots[1 - slot] = None;
        }
    }

    fn expire(&mut self) {
        for running in self.slots.iter_mut().flatten() {
            running.ended = Ended::Deadline;
        }
    }

    fn end(&mut self, slot: usize, ended: Ended) {
        if let Some(mut running) = self.slots[slot].take() {
            running.ended = ended;
        }
        if ended != Ended::Succeeded {
            self.failures += 1;
        }
    }
}

async fn step_of<T, E, Fut: Future<Output = Result<T, E>>>(
    slot: &mut Option<Running<Fut>>,
    header_timeout: Duration,
) -> Step<T, E> {
    match slot {
        Some(running) => running.step(header_timeout).await,
        None => pending().await,
    }
}

pub fn is_retryable_status(status: u16) -> bool {
    RETRYABLE_STATUSES.contains(&status)
}

fn retry_delay<E: Error + 'static>(
    error: &E,
    failures: u32,
    progress: Progress,
) -> Option<Duration> {
    if progress.first_event.is_some()
        || progress
            .headers
            .is_some_and(|(_, code)| (200..300).contains(&code))
    {
        return None;
    }
    let error: &(dyn Error + 'static) = error;
    if let Some(status) = provider_status(error) {
        if progress
            .headers
            .is_some_and(|(_, code)| code != status.status)
        {
            return None;
        }
        return is_retryable_status(status.status)
            .then(|| status.retry_after.unwrap_or_else(|| backoff(failures)))
            .filter(|delay| *delay <= Duration::from_mins(1));
    }
    provider_transport(error)
        .filter(|error| error.unsent() && progress.headers.is_none())
        .map(|_| backoff(failures))
}

fn backoff(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(8);
    FIRST_BACKOFF
        .saturating_mul(1 << doublings)
        .min(MAX_BACKOFF)
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
