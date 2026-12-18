use std::sync::Arc;
use std::time::SystemTime;

use chatbot_platform::background::Task;
use thiserror::Error;
use tokio::task::JoinError;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;

use super::prune::Retention;

#[derive(Debug)]
pub struct Pruner {
    cancel: CancellationToken,
    task: Task,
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
        let task = Task::start(run(retention, cancel.clone()));
        Self { cancel, task }
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn stop(&self, deadline: Instant) -> Result<(), StopError> {
        self.cancel.cancel();
        self.task
            .join(deadline)
            .await
            .map_err(|_| StopError::Expired)?
            .map_err(StopError::Failed)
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
