use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::observation::{Observation, Recorder};
use super::repository::Repository;

const QUEUE_SIZE: usize = 256;
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const WRITE_BATCH: usize = 64;

pub struct Writer {
    repository: Arc<Repository>,
    running: Mutex<Option<Running>>,
}

struct Running {
    queue: mpsc::Sender<Observation>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CloseError {
    #[error("close analytics writer: queued observations outlived the deadline")]
    Expired,
    #[error("close analytics writer: writer task panicked")]
    Panicked,
}

impl Writer {
    pub fn start(repository: Arc<Repository>) -> Self {
        let (queue, observations) = mpsc::channel(QUEUE_SIZE);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(drain(Arc::clone(&repository), observations, stopped));
        Self {
            repository,
            running: Mutex::new(Some(Running { queue, stop, task })),
        }
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        let Some(Running {
            queue,
            stop,
            mut task,
        }) = self.running().take()
        else {
            return Ok(());
        };
        drop(queue);
        let (joined, expired) =
            if let Ok(joined) = tokio::time::timeout_at(deadline, &mut task).await {
                (joined, false)
            } else {
                stop.send(()).ok();
                (task.await, true)
            };
        match joined {
            Err(error) if error.is_panic() => Err(CloseError::Panicked),
            _ if expired => Err(CloseError::Expired),
            _ => Ok(()),
        }
    }

    fn running(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Recorder for Writer {
    fn record(&self, observation: Observation) {
        let queued = self
            .running()
            .as_ref()
            .is_some_and(|running| running.queue.try_send(observation).is_ok());
        if !queued {
            self.repository.count_recording_error();
        }
    }
}

async fn drain(
    repository: Arc<Repository>,
    mut observations: mpsc::Receiver<Observation>,
    mut stopped: oneshot::Receiver<()>,
) {
    loop {
        let mut batch = Vec::with_capacity(WRITE_BATCH);
        let received = tokio::select! {
            biased;
            _ = &mut stopped => break,
            received = observations.recv_many(&mut batch, WRITE_BATCH) => received,
        };
        if received == 0 {
            return;
        }
        repository
            .persist_batch(batch, Instant::now() + WRITE_TIMEOUT)
            .await;
    }
    observations.close();
    while observations.try_recv().is_ok() {
        repository.count_recording_error();
    }
}
