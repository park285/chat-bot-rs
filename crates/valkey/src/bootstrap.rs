use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use redis::RedisError;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_util::sync::CancellationToken;

use super::client::Valkey;
use super::target::{ConfigError, Target};

pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

const MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::new(45).unwrap();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    pub budget: Duration,
    pub interval: Duration,
    pub max_attempts: NonZeroU32,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            budget: Duration::from_secs(45),
            interval: Duration::from_secs(1),
            max_attempts: MAX_ATTEMPTS,
        }
    }
}

#[derive(Debug)]
pub enum Failure<E> {
    Error(E),
    TimedOut,
}

impl<E: fmt::Display> fmt::Display for Failure<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error(error) => error.fmt(formatter),
            Self::TimedOut => formatter.write_str("valkey bootstrap time budget exhausted"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for Failure<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Error(error) => error.source(),
            Self::TimedOut => None,
        }
    }
}

#[derive(Debug)]
pub enum BootstrapError<E = RedisError> {
    Config(ConfigError),
    Canceled { attempts: u32 },
    Exhausted { attempts: u32, last: Failure<E> },
}

impl<E: fmt::Display> fmt::Display for BootstrapError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => error.fmt(formatter),
            Self::Canceled { attempts } => {
                write!(
                    formatter,
                    "valkey bootstrap canceled after {attempts} attempt(s)"
                )
            }
            Self::Exhausted { attempts, .. } => write!(
                formatter,
                "valkey bootstrap failed after {attempts} attempt(s)"
            ),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for BootstrapError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => std::error::Error::source(error),
            Self::Exhausted { last, .. } => Some(last),
            Self::Canceled { .. } => None,
        }
    }
}

impl Retry {
    pub async fn run<T, E, F, Fut>(
        self,
        cancel: &CancellationToken,
        mut start: F,
    ) -> Result<T, BootstrapError<E>>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: std::error::Error + 'static,
    {
        let deadline = Instant::now() + self.budget;
        let mut attempts = 0;
        while !cancel.is_cancelled() {
            attempts += 1;
            let failure = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                outcome = timeout_at(deadline, start()) => match outcome {
                    Ok(Ok(value)) => return Ok(value),
                    Ok(Err(error)) => Failure::Error(error),
                    Err(_) => Failure::TimedOut,
                },
            };
            let next = Instant::now() + self.interval;
            if attempts >= self.max_attempts.get()
                || next >= deadline
                || matches!(failure, Failure::TimedOut)
            {
                return Err(BootstrapError::Exhausted {
                    attempts,
                    last: failure,
                });
            }
            tracing::warn!(
                attempt = attempts,
                retry_in_ms = self.interval.as_millis(),
                error = &failure as &(dyn std::error::Error + 'static),
                "valkey_bootstrap_retrying"
            );
            drop(failure);
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = sleep_until(next) => {}
            }
        }
        Err(BootstrapError::Canceled { attempts })
    }
}

fn manager_config() -> ConnectionManagerConfig {
    ConnectionManagerConfig::new()
        .set_connection_timeout(Some(CONNECTION_TIMEOUT))
        .set_response_timeout(Some(RESPONSE_TIMEOUT))
        .set_number_of_retries(0)
}

pub async fn connect(
    target: &Target,
    retry: Retry,
    cancel: &CancellationToken,
) -> Result<Valkey, BootstrapError> {
    let client = target.client().map_err(BootstrapError::Config)?;
    let connection = retry
        .run(cancel, || {
            let client = client.clone();
            async move {
                let mut manager =
                    ConnectionManager::new_with_config(client, manager_config()).await?;
                redis::cmd("PING")
                    .query_async::<()>(&mut manager)
                    .await
                    .map(|()| manager)
            }
        })
        .await?;
    Ok(Valkey::new(connection, target.endpoint()))
}
