use std::fmt;

use chatbot_inbox::panic_message;
use chatbot_platform::background::Task;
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
        let cancel = parent.child_token();
        let inner = tokio::spawn(run(cancel.clone()));
        let work = inner.abort_handle();
        let observer = Task::start(async move {
            if let Err(error) = inner.await
                && error.is_panic()
            {
                tracing::error!(
                    task = name,
                    panic = %panic_message(error.into_panic()),
                    "task_panic_recovered"
                );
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
