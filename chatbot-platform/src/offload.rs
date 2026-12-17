use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::task::JoinError;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("offloaded blocking work canceled")]
pub struct Canceled;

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
        #[cfg(any(test, feature = "test-support"))]
        let still = hold_paused_clock();
        let Ok(permit) = self.permits.acquire().await else {
            return Err(Canceled);
        };
        #[cfg(any(test, feature = "test-support"))]
        drop(still);
        let outcome = tokio::task::spawn_blocking(move || {
            let result = work();
            drop(permit);
            result
        })
        .await;
        resolve_join(outcome)
    }
}

#[cfg(any(test, feature = "test-support"))]
fn hold_paused_clock() -> std::sync::mpsc::Sender<()> {
    let (still, released) = std::sync::mpsc::channel();
    drop(tokio::task::spawn_blocking(move || released.recv()));
    still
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
