use std::fmt;

use chatbot_platform::background::{Task, panic_message};
use tokio::task::AbortHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub struct LoopTimeout {
    name: &'static str,
}

impl fmt::Display for LoopTimeout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "stop {}: deadline exceeded", self.name)
    }
}

pub(super) struct BackgroundLoop {
    name: &'static str,
    cancel: CancellationToken,
    observer: Task,
    work: AbortHandle,
}

impl BackgroundLoop {
    pub(super) fn start<F, R>(parent: &CancellationToken, name: &'static str, run: F) -> Self
    where
        F: FnOnce(CancellationToken) -> R,
        R: Future<Output = ()> + Send + 'static,
    {
        Self::start_observed(parent, name, None, run)
    }

    pub(super) fn start_observed<F, R>(
        parent: &CancellationToken,
        name: &'static str,
        failure: Option<CancellationToken>,
        run: F,
    ) -> Self
    where
        F: FnOnce(CancellationToken) -> R,
        R: Future<Output = ()> + Send + 'static,
    {
        let cancel = parent.child_token();
        let stopped = cancel.clone();
        let future = run(cancel.clone());
        let inner = tokio::spawn(async move {
            future.await;
            stopped.is_cancelled()
        });
        let work = inner.abort_handle();
        let observer = Task::start(async move {
            match inner.await {
                Ok(true) => return,
                Err(error) if error.is_cancelled() => return,
                Err(error) => {
                    let panic = panic_message(error.into_panic());
                    tracing::error!(task = name, %panic, "task_panic_recovered");
                }
                Ok(false) => {}
            }
            if let Some(failure) = failure {
                failure.cancel();
            }
        });
        Self {
            name,
            cancel,
            observer,
            work,
        }
    }

    pub(super) async fn stop(&self, deadline: Instant) -> Result<(), LoopTimeout> {
        self.cancel.cancel();
        if self.ended(deadline).await {
            return Ok(());
        }
        self.work.abort();
        Err(LoopTimeout { name: self.name })
    }

    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(super) async fn ended(&self, deadline: Instant) -> bool {
        self.observer.join(deadline).await.is_ok()
    }
}
