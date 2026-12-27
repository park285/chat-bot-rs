use std::fmt;
use std::future::{Ready, pending, ready};
use std::net::TcpListener;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{BootstrapError, Failure, Retry, Target, connect};
use chatbot_platform::errorchain::Chain;
use chatbot_platform::valkey::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("connection refused")
    }
}

impl std::error::Error for Refused {}

fn failing(calls: &AtomicU32, failures: u32) -> Ready<Result<&'static str, Refused>> {
    ready(if calls.fetch_add(1, Ordering::SeqCst) < failures {
        Err(Refused)
    } else {
        Ok("connected")
    })
}

#[tokio::test(start_paused = true)]
async fn retries_transient_failures_at_the_retry_interval() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let connected = Retry::default()
        .run(&CancellationToken::new(), || failing(&calls, 2))
        .await;
    assert_eq!(connected.ok(), Some("connected"));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(started.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn instant_failures_stop_at_45_attempts_inside_the_budget() {
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let error = Retry::default()
        .run(&CancellationToken::new(), || failing(&calls, u32::MAX))
        .await
        .expect_err("budget exhausted");
    assert!(
        matches!(
            error,
            BootstrapError::Exhausted {
                attempts: 45,
                last: Failure::Error(Refused)
            }
        ),
        "{error}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 45);
    assert_eq!(started.elapsed(), Duration::from_secs(44));
}

#[tokio::test(start_paused = true)]
async fn attempt_cap_bounds_fast_retries() {
    let calls = AtomicU32::new(0);
    let retry = Retry {
        interval: Duration::from_millis(10),
        max_attempts: NonZeroU32::new(3).expect("non-zero"),
        ..Retry::default()
    };
    let error = retry
        .run(&CancellationToken::new(), || failing(&calls, u32::MAX))
        .await
        .expect_err("attempt cap");
    assert!(
        matches!(error, BootstrapError::Exhausted { attempts: 3, .. }),
        "{error}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test(start_paused = true)]
async fn blocked_attempt_is_bounded_by_the_total_budget() {
    let started = Instant::now();
    let error = Retry::default()
        .run(&CancellationToken::new(), pending::<Result<(), Refused>>)
        .await
        .expect_err("budget exhausted");
    assert!(
        matches!(
            error,
            BootstrapError::Exhausted {
                attempts: 1,
                last: Failure::TimedOut
            }
        ),
        "{error}"
    );
    assert!(Chain(&error).to_string().contains("time budget exhausted"));
    assert_eq!(started.elapsed(), Duration::from_secs(45));
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_the_retry_wait_and_blocked_attempts() {
    let cancel = CancellationToken::new();
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let error = Retry::default()
        .run(&cancel, || {
            cancel.cancel();
            failing(&calls, u32::MAX)
        })
        .await
        .expect_err("canceled");
    assert!(
        matches!(error, BootstrapError::Canceled { attempts: 1 }),
        "{error}"
    );
    assert_eq!(started.elapsed(), Duration::ZERO);

    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let error = Retry::default()
        .run(&cancel, pending::<Result<(), Refused>>)
        .await
        .expect_err("canceled");
    assert!(
        matches!(error, BootstrapError::Canceled { attempts: 1 }),
        "{error}"
    );
    assert_eq!(started.elapsed(), Duration::from_secs(3));
}

#[tokio::test(start_paused = true)]
async fn cancellation_during_backoff_stops_before_the_next_connection() {
    let cancel = CancellationToken::new();
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let retry = Retry::default();
    let delay = retry.interval / 2;
    let (result, ()) = tokio::join!(retry.run(&cancel, || failing(&calls, 1)), async {
        tokio::time::sleep(delay).await;
        cancel.cancel();
    });
    assert!(matches!(
        result,
        Err(BootstrapError::Canceled { attempts: 1 })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(started.elapsed(), delay);
}

#[tokio::test(start_paused = true)]
async fn canceled_context_makes_no_attempt() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let calls = AtomicU32::new(0);
    let error = Retry::default()
        .run(&cancel, || failing(&calls, 0))
        .await
        .expect_err("canceled");
    assert!(
        matches!(error, BootstrapError::Canceled { attempts: 0 }),
        "{error}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn refused_endpoint_exhausts_a_short_budget_with_the_last_error() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let target = Target::parse(&Settings {
        url: &format!("redis://{address}"),
        ..Settings::default()
    })
    .expect("target");
    let retry = Retry {
        budget: Duration::from_secs(30),
        interval: Duration::from_millis(50),
        max_attempts: NonZeroU32::new(3).expect("non-zero"),
    };
    let error = connect(&target, retry, &CancellationToken::new())
        .await
        .err()
        .expect("refused endpoint");
    let message = Chain(&error).to_string();
    assert!(
        matches!(error, BootstrapError::Exhausted { attempts: 3, .. }),
        "{message}"
    );
    assert!(
        message.starts_with("valkey bootstrap failed after 3 attempt(s): "),
        "{message}"
    );
}
