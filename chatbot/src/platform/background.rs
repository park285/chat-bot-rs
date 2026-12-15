use tokio::sync::Mutex;
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{Instant, error::Elapsed, timeout_at};

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct Task {
    running: Mutex<Option<JoinHandle<()>>>,
}

impl Task {
    pub(crate) fn start(run: impl Future<Output = ()> + Send + 'static) -> Self {
        Self {
            running: Mutex::new(Some(tokio::spawn(run))),
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.running
            .try_lock()
            .is_ok_and(|slot| slot.as_ref().is_none_or(JoinHandle::is_finished))
    }

    pub(crate) async fn join(&self, deadline: Instant) -> Result<Result<(), JoinError>, Elapsed> {
        let mut slot = timeout_at(deadline, self.running.lock()).await?;
        let Some(handle) = slot.as_mut() else {
            return Ok(Ok(()));
        };
        let result = timeout_at(deadline, handle).await?;
        *slot = None;
        Ok(result)
    }
}
