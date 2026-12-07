use std::sync::Arc;
use std::time::SystemTime;

use thiserror::Error;
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{Instant, MissedTickBehavior, interval_at, timeout_at};
use tokio_util::sync::CancellationToken;

use super::prune::Retention;

#[derive(Debug)]
pub struct Pruner {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Debug, Error)]
pub enum StopError {
    #[error("wait for question usage pruner: deadline expired")]
    Expired,
    #[error("question usage pruner failed")]
    Failed(#[source] JoinError),
}

impl Pruner {
    pub fn start(retention: Arc<Retention>) -> Self {
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(retention, cancel.clone()));
        Self { cancel, task }
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn stop(mut self, deadline: Instant) -> Result<(), StopError> {
        self.cancel.cancel();
        match timeout_at(deadline, &mut self.task).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(StopError::Failed(error)),
            Err(_) => {
                self.task.abort();
                Err(StopError::Expired)
            }
        }
    }
}

impl Drop for Pruner {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn run(retention: Arc<Retention>, cancel: CancellationToken) {
    let interval = retention.policy().interval();
    let mut ticks = interval_at(Instant::now() + interval, interval);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            _ = retention.run_pass(SystemTime::now()) => {}
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            _ = ticks.tick() => {}
        }
    }
}
