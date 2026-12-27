use std::any::Any;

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
    pub fn start(run: impl Future<Output = ()> + Send + 'static) -> Self {
        Self {
            running: Mutex::new(Some(tokio::spawn(run))),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.running
            .try_lock()
            .is_ok_and(|slot| slot.as_ref().is_none_or(JoinHandle::is_finished))
    }

    pub async fn join(&self, deadline: Instant) -> Result<Result<(), JoinError>, Elapsed> {
        let mut slot = timeout_at(deadline, self.running.lock()).await?;
        let Some(handle) = slot.as_mut() else {
            return Ok(Ok(()));
        };
        let result = timeout_at(deadline, handle).await?;
        *slot = None;
        Ok(result)
    }
}

pub fn panic_message(payload: Box<dyn Any + Send>) -> String {
    let payload = match payload.downcast::<String>() {
        Ok(message) => return *message,
        Err(payload) => payload,
    };
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        return (*message).to_owned();
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload))) {
        Ok(()) => "Box<dyn Any>".to_owned(),
        Err(nested) => {
            if let Err(recursive) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(nested)))
            {
                std::mem::forget(recursive);
            }
            "Box<dyn Any> (panic dropping payload)".to_owned()
        }
    }
}
