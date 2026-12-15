use std::num::NonZeroUsize;
use std::panic;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::timeout;

use super::{CheckError, CheckRequest, Enforcement, Evaluation, Guard, PartsCheckRequest, Source};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct BlockingGuard {
    guard: Arc<Guard>,
    permits: Arc<Semaphore>,
    permit_wait: Duration,
}

impl BlockingGuard {
    pub fn new(guard: Arc<Guard>, concurrency: NonZeroUsize, permit_wait: Duration) -> Self {
        Self {
            guard,
            permits: Arc::new(Semaphore::new(concurrency.get())),
            permit_wait,
        }
    }

    pub async fn keeps_session_context(&self, text: &str) -> Result<bool, CheckError> {
        match self
            .check(
                text.to_owned(),
                Source::SessionContext,
                Enforcement::Persistent,
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(CheckError::Blocked(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn check(
        &self,
        text: String,
        source: Source,
        enforcement: Enforcement,
    ) -> Result<Evaluation, CheckError> {
        self.run_check(source, move |guard| {
            guard.check(CheckRequest {
                text: &text,
                source,
                enforcement,
            })
        })
        .await
    }

    pub async fn check_parts(
        &self,
        parts: Vec<String>,
        source: Source,
        enforcement: Enforcement,
    ) -> Result<Evaluation, CheckError> {
        self.run_check(source, move |guard| {
            let borrowed: Vec<&str> = parts.iter().map(String::as_str).collect();
            guard.check_parts(PartsCheckRequest {
                parts: &borrowed,
                source,
                enforcement,
            })
        })
        .await
    }

    pub(crate) async fn blocked_fields(
        &self,
        fields: Vec<String>,
        source: Source,
        enforcement: Enforcement,
    ) -> Result<Vec<bool>, CheckError> {
        self.run_check(source, move |guard| {
            fields
                .iter()
                .map(|text| {
                    match guard.check(CheckRequest {
                        text,
                        source,
                        enforcement,
                    }) {
                        Ok(_) => Ok(false),
                        Err(CheckError::Blocked(_)) => Ok(true),
                        Err(error) => Err(error),
                    }
                })
                .collect()
        })
        .await
    }

    async fn run_check<T, F>(&self, source: Source, work: F) -> Result<T, CheckError>
    where
        T: Send + 'static,
        F: FnOnce(&Guard) -> Result<T, CheckError> + Send + 'static,
    {
        let Ok(Ok(permit)) =
            timeout(self.permit_wait, Arc::clone(&self.permits).acquire_owned()).await
        else {
            tracing::warn!(source = source.as_str(), "prompt_guard_permit_unavailable");
            return Err(CheckError::GuardUnavailable);
        };
        let guard = Arc::clone(&self.guard);
        let checked = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work(&guard)
        })
        .await;
        match checked {
            Ok(result) => result,
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(CheckError::GuardUnavailable),
        }
    }
}
