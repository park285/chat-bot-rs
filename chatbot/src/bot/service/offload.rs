use std::fmt;

use tokio::sync::Semaphore;
use tokio::task::JoinError;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Canceled;

impl fmt::Display for Canceled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("offloaded blocking work canceled")
    }
}

impl std::error::Error for Canceled {}

pub struct Offload {
    inline_bytes: usize,
    permits: Semaphore,
}

impl Offload {
    pub const fn new(inline_bytes: usize, permits: usize) -> Self {
        Self {
            inline_bytes,
            permits: Semaphore::const_new(permits),
        }
    }

    pub const fn fits_inline(&self, bytes: usize) -> bool {
        bytes <= self.inline_bytes
    }

    pub async fn try_run<T, F>(&'static self, work: F) -> Result<T, Canceled>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let Ok(permit) = self.permits.acquire().await else {
            return Err(Canceled);
        };
        let outcome = tokio::task::spawn_blocking(move || {
            let result = work();
            drop(permit);
            result
        })
        .await;
        resolve_join(outcome)
    }
}

fn resolve_join<T>(outcome: Result<T, JoinError>) -> Result<T, Canceled> {
    match outcome {
        Ok(value) => Ok(value),
        Err(error) => match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Err(Canceled),
        },
    }
}
