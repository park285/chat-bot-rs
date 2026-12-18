use std::error::Error;
use std::fmt;
use std::future::{Ready, pending, ready};
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use chatbot_observability::analytics::{Outcome, Provider};
use http::HeaderMap;
use http::header::{HeaderValue, RETRY_AFTER};
use tokio::time::{Instant, sleep};

use super::{
    Abandonment, Attempt, Ended, Failed, Label, Observer, Policy, Probe, retry_after, run,
};
use crate::ai::{StatusError, TransportError};

const LABEL: Label = Label {
    provider: Provider::Vertex,
    operation: "generation",
};

fn policy(max_attempts: u32, hedge_after: Option<u64>) -> Policy {
    Policy {
        max_attempts: NonZeroU32::new(max_attempts).unwrap(),
        header_timeout: Duration::from_secs(30),
        hedge_after: hedge_after.map(Duration::from_secs),
        observer: None,
    }
}

fn status(code: u16, retry_after: Option<u64>) -> Rejected {
    Rejected(Box::new(StatusError {
        retry_after: retry_after.map(Duration::from_secs),
        ..StatusError::new("generation", code)
    }))
}

fn next(calls: &AtomicU32) -> u32 {
    calls.fetch_add(1, Ordering::Relaxed) + 1
}

fn deadline(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds)
}

struct Dropped<'a>(&'a AtomicU32);

impl Drop for Dropped<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct Rejected(Box<StatusError>);

impl fmt::Display for Rejected {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "generation rejected: {}", self.0)
    }
}

impl Error for Rejected {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.0)
    }
}

async fn respond(probe: Probe, value: u32, first_event: u64, done: u64) -> Result<u32, Rejected> {
    probe.headers(200);
    sleep(Duration::from_secs(first_event)).await;
    probe.first_event();
    sleep(Duration::from_secs(done - first_event)).await;
    Ok(value)
}

async fn stall(probe: Probe, headers: bool, drops: &AtomicU32) -> Result<u32, Rejected> {
    let _guard = Dropped(drops);
    if headers {
        probe.headers(200);
    }
    pending().await
}

fn fail(probe: &Probe, error: Rejected) -> Ready<Result<u32, Rejected>> {
    probe.headers(error.0.status);
    ready(Err(error))
}

#[tokio::test(start_paused = true)]
async fn first_event_before_the_hedge_threshold_keeps_a_single_attempt() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let result = run(policy(3, Some(20)), deadline(180), LABEL, |probe| {
        let number = next(&calls);
        respond(probe, number, 1, 60)
    })
    .await;
    assert_eq!(result.unwrap(), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn waiting_for_headers_starts_one_hedge_and_drops_the_loser() {
    let (calls, drops) = (AtomicU32::new(0), AtomicU32::new(0));
    let drops = &drops;
    let started = Instant::now();
    let result = run(policy(3, Some(20)), deadline(180), LABEL, |probe| {
        let number = next(&calls);
        async move {
            match number {
                1 => stall(probe, false, drops).await,
                _ => respond(probe, number, 3, 4).await,
            }
        }
    })
    .await;
    assert_eq!(result.unwrap(), 2);
    assert_eq!(
        (calls.load(Ordering::Relaxed), drops.load(Ordering::Relaxed)),
        (2, 1)
    );
    assert_eq!(started.elapsed(), Duration::from_secs(24));
}

#[tokio::test(start_paused = true)]
async fn missing_headers_stop_without_resending() {
    let (calls, drops) = (AtomicU32::new(0), AtomicU32::new(0));
    let drops = &drops;
    let started = Instant::now();
    let result = run(policy(3, None), deadline(180), LABEL, |probe| {
        let number = next(&calls);
        async move {
            match number {
                1 => stall(probe, false, drops).await,
                _ => respond(probe, number, 0, 1).await,
            }
        }
    })
    .await;
    assert!(matches!(result, Err(Failed::HeaderTimeout(_))));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn retryable_status_waits_for_retry_after() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let result = run(policy(3, None), deadline(180), LABEL, |probe| {
        let number = next(&calls);
        async move {
            match number {
                1 => fail(&probe, status(503, Some(3))).await,
                _ => respond(probe, number, 0, 1).await,
            }
        }
    })
    .await;
    assert_eq!(result.unwrap(), 2);
    assert_eq!(started.elapsed(), Duration::from_secs(4));
}

#[tokio::test(start_paused = true)]
async fn client_errors_are_returned_without_retry() {
    let calls = AtomicU32::new(0);
    let result = run(policy(3, None), deadline(180), LABEL, |probe| {
        next(&calls);
        fail(&probe, status(400, None))
    })
    .await;
    assert!(matches!(
        result,
        Err(Failed::Provider(Rejected(ref error))) if error.status == 400
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn retries_stop_at_the_attempt_limit_with_growing_backoff() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let result = run(policy(3, None), deadline(180), LABEL, |probe| {
        next(&calls);
        fail(&probe, status(503, None))
    })
    .await;
    assert!(matches!(
        result,
        Err(Failed::Provider(Rejected(ref error))) if error.status == 503
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 3);
    assert_eq!(started.elapsed(), Duration::from_millis(750));
}

#[tokio::test(start_paused = true)]
async fn retry_after_past_the_deadline_returns_the_provider_error_now() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let result = run(policy(3, None), deadline(60), LABEL, |probe| {
        next(&calls);
        fail(&probe, status(429, Some(120)))
    })
    .await;
    assert!(matches!(
        result,
        Err(Failed::Provider(Rejected(ref error))) if error.status == 429
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(started.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn unrepresentable_retry_after_returns_the_provider_error_now() {
    for attempts in [1, 3] {
        let calls = AtomicU32::new(0);
        let started = Instant::now();
        let result = run(policy(attempts, None), deadline(180), LABEL, |probe| {
            next(&calls);
            fail(&probe, status(429, Some(u64::MAX)))
        })
        .await;
        assert!(matches!(
            result,
            Err(Failed::Provider(Rejected(ref error))) if error.status == 429
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }
}

#[tokio::test(start_paused = true)]
async fn deadline_cancels_the_running_attempt() {
    let drops = AtomicU32::new(0);
    let drops = &drops;
    let started = Instant::now();
    let result = run(policy(3, None), deadline(10), LABEL, |probe| {
        stall(probe, true, drops)
    })
    .await;
    assert!(matches!(result, Err(Failed::Deadline)));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn connection_failures_retry_after_backoff() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let result = run(policy(2, None), deadline(180), LABEL, |_probe| {
        let number = next(&calls);
        ready(
            (number > 1)
                .then_some(number)
                .ok_or_else(|| TransportError::before_submission("generation", false)),
        )
    })
    .await;
    assert_eq!(result.unwrap(), 2);
    assert_eq!(started.elapsed(), Duration::from_millis(250));
}

#[test]
fn retry_after_reads_delta_seconds_and_http_dates() {
    let at = |value: &'static str, now: u64| {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static(value));
        retry_after(&headers, SystemTime::UNIX_EPOCH + Duration::from_secs(now))
    };
    let date = "Sun, 06 Nov 1994 08:49:37 GMT";
    assert_eq!(at("7", 0), Some(Duration::from_secs(7)));
    assert_eq!(at(date, 784_111_772), Some(Duration::from_secs(5)));
    assert_eq!(at(date, 784_111_900), Some(Duration::ZERO));
    assert_eq!(at("soon", 0), None);
    assert_eq!(retry_after(&HeaderMap::new(), SystemTime::UNIX_EPOCH), None);
}

type Cuts = Mutex<Vec<(Outcome, bool)>>;

struct Abandoned<'a>(Abandonment, &'a Cuts);

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        let cut = (self.0.outcome(), self.0.header_timed_out());
        self.1.lock().unwrap().push(cut);
    }
}

async fn linger(probe: Probe, headers: bool, outcomes: &Cuts) -> Result<u32, Rejected> {
    let _guard = Abandoned(probe.abandonment(), outcomes);
    if headers {
        probe.headers(200);
    }
    pending().await
}

#[tokio::test(start_paused = true)]
async fn timed_out_attempts_are_failures_and_hedge_losers_are_canceled() {
    let outcomes = Mutex::new(Vec::new());
    let outcomes = &outcomes;
    let calls = AtomicU32::new(0);
    let hedged = run(policy(2, Some(20)), deadline(180), LABEL, |probe| {
        let number = next(&calls);
        async move {
            match number {
                1 => linger(probe, false, outcomes).await,
                _ => respond(probe, number, 0, 1).await,
            }
        }
    })
    .await;
    assert_eq!(hedged.unwrap(), 2);
    let silent = run(policy(1, None), deadline(180), LABEL, |probe| {
        linger(probe, false, outcomes)
    })
    .await;
    assert!(matches!(silent, Err(Failed::HeaderTimeout(_))));
    let late = run(policy(1, None), deadline(10), LABEL, |probe| {
        linger(probe, true, outcomes)
    })
    .await;
    assert!(matches!(late, Err(Failed::Deadline)));
    assert_eq!(
        *outcomes.lock().unwrap(),
        [
            (Outcome::Canceled, false),
            (Outcome::Failed, true),
            (Outcome::Failed, false)
        ]
    );
}

type Report = (Ended, bool, Option<u16>, Option<Duration>, Duration);

fn report(ended: Ended, hedge: bool, first_event: Option<u64>, total: u64) -> Report {
    (
        ended,
        hedge,
        Some(200),
        first_event.map(Duration::from_secs),
        Duration::from_secs(total),
    )
}

#[derive(Default)]
struct Recorded(Mutex<Vec<Report>>);

impl Observer for Recorded {
    fn observe(&self, attempt: &Attempt) {
        self.0.lock().unwrap().push((
            attempt.ended,
            attempt.hedge,
            attempt.status,
            attempt.first_event,
            attempt.total,
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn every_attempt_is_reported_to_the_observer() {
    let recorded: &'static Recorded = Box::leak(Box::default());
    let (calls, drops) = (AtomicU32::new(0), AtomicU32::new(0));
    let drops = &drops;
    let hedged = run(
        policy(3, Some(20)).observed_by(recorded),
        deadline(180),
        LABEL,
        |probe| {
            let number = next(&calls);
            async move {
                match number {
                    1 => stall(probe, false, drops).await,
                    _ => respond(probe, number, 3, 4).await,
                }
            }
        },
    )
    .await;
    assert_eq!(hedged.unwrap(), 2);
    let late = run(
        policy(1, None).observed_by(recorded),
        deadline(10),
        LABEL,
        |probe| stall(probe, true, drops),
    )
    .await;
    assert!(matches!(late, Err(Failed::Deadline)));
    assert_eq!(
        *recorded.0.lock().unwrap(),
        [
            (Ended::Canceled, false, None, None, Duration::from_secs(23)),
            report(Ended::Succeeded, true, Some(3), 4),
            report(Ended::Deadline, false, None, 10),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn ambiguous_transport_never_resends() {
    for response in [None, Some(200)] {
        let calls = AtomicU32::new(0);
        let result = run(policy(3, None), deadline(180), LABEL, |probe| {
            next(&calls);
            ambiguous_submission(&probe, response)
        })
        .await;
        assert!(matches!(result, Err(Failed::Provider(_))));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn retry_after_above_a_minute_stops_even_with_spare_budget() {
    let calls = AtomicU32::new(0);
    let result = run(policy(3, None), deadline(180), LABEL, |probe| {
        next(&calls);
        fail(&probe, status(429, Some(61)))
    })
    .await;
    assert!(matches!(result, Err(Failed::Provider(_))));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

fn ambiguous_submission(probe: &Probe, status: Option<u16>) -> Ready<Result<(), TransportError>> {
    if let Some(status) = status {
        probe.headers(status);
    }
    ready(Err(TransportError::new("generation", false)))
}

#[tokio::test(start_paused = true)]
async fn headers_stop_hedging_even_when_the_first_event_is_delayed() {
    for code in [200, 429, 503] {
        let calls = AtomicU32::new(0);
        let result = run(policy(3, Some(2)), deadline(60), LABEL, |probe| {
            slow_body(probe, code, next(&calls))
        })
        .await;
        assert_eq!(result.expect("response"), 1);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn one_ambiguous_attempt_prevents_retry_when_the_other_attempt_is_rejected() {
    for (first_event, ambiguous) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        let calls = AtomicU32::new(0);
        let result = run(policy(3, Some(2)), deadline(60), LABEL, |probe| {
            interrupted_pair(probe, first_event, next(&calls) == ambiguous)
        })
        .await;
        assert!(matches!(result, Err(Failed::Provider(_))));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}

async fn interrupted_pair(
    probe: Probe,
    first_event: bool,
    ambiguous: bool,
) -> Result<u32, Rejected> {
    sleep(Duration::from_secs(3)).await;
    if ambiguous {
        probe.headers(200);
        if first_event {
            probe.first_event();
        }
        return Err(status(503, None));
    }
    fail(&probe, status(503, None)).await
}

async fn slow_body(probe: Probe, code: u16, number: u32) -> Result<u32, Rejected> {
    probe.headers(code);
    sleep(Duration::from_secs(5)).await;
    Ok(number)
}

#[tokio::test(start_paused = true)]
async fn retries_respect_the_longest_retry_after_across_both_attempts() {
    let calls = AtomicU32::new(0);
    let start = Instant::now();
    let result = run(policy(3, Some(2)), deadline(60), LABEL, |probe| {
        let number = next(&calls);
        async move {
            sleep(Duration::from_secs(3)).await;
            match number {
                1 => fail(&probe, status(429, Some(15))).await,
                2 => fail(&probe, status(503, Some(1))).await,
                _ => Ok(number),
            }
        }
    })
    .await;
    assert_eq!(result.expect("retry"), 3);
    assert_eq!(start.elapsed(), Duration::from_secs(21));
}

#[tokio::test(start_paused = true)]
async fn a_hedged_refusal_keeps_an_earlier_uncertain_header_timeout() {
    for code in [400, 429] {
        let calls = AtomicU32::new(0);
        let result = run(policy(3, Some(2)), deadline(60), LABEL, |probe| {
            delayed_refusal(probe, next(&calls), code)
        })
        .await;
        assert!(
            matches!(result, Err(Failed::HeaderTimeout(_))),
            "{result:?}"
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_later_refusal_only_supersedes_a_proven_rejection() {
    for (earlier, expected) in [(503, 503), (429, 400)] {
        let calls = AtomicU32::new(0);
        let result = run(policy(3, None), deadline(10), LABEL, |probe| {
            let code = [earlier, 400][usize::try_from(next(&calls) - 1).unwrap()];
            fail(&probe, status(code, None))
        })
        .await;
        let Err(Failed::Provider(Rejected(error))) = result else {
            panic!("expected provider failure")
        };
        assert_eq!(error.status, expected);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}

async fn delayed_refusal(probe: Probe, index: u32, code: u16) -> Result<u32, Rejected> {
    if index == 1 {
        return pending().await;
    }
    sleep(Duration::from_secs(29)).await;
    fail(&probe, status(code, None)).await
}
