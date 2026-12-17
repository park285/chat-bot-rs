use std::fmt;

use chatbot_state::inbox::panic_message;
use tokio::sync::Mutex;
use tokio::task::{AbortHandle, JoinHandle};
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
    task: Mutex<Option<Running>>,
}

struct Running {
    observer: JoinHandle<()>,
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
        let observer = tokio::spawn(async move {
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
            task: Mutex::new(Some(Running { observer, work })),
        }
    }

    pub(super) async fn stop(&self, deadline: Instant) -> Result<(), LoopTimeout> {
        self.cancel.cancel();
        let mut slot = tokio::time::timeout_at(deadline, self.task.lock())
            .await
            .map_err(|_| LoopTimeout { name: self.name })?;
        let Some(running) = slot.as_mut() else {
            return Ok(());
        };
        if tokio::time::timeout_at(deadline, &mut running.observer)
            .await
            .is_ok()
        {
            *slot = None;
            return Ok(());
        }
        running.work.abort();
        Err(LoopTimeout { name: self.name })
    }

    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(super) async fn ended(&self, deadline: Instant) -> bool {
        let Ok(mut slot) = tokio::time::timeout_at(deadline, self.task.lock()).await else {
            return false;
        };
        let Some(running) = slot.as_mut() else {
            return true;
        };
        if tokio::time::timeout_at(deadline, &mut running.observer)
            .await
            .is_ok()
        {
            *slot = None;
            return true;
        }
        false
    }
}
