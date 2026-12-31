use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{Instant, timeout_at};

use super::repository::Repository;
use chatbot_observability::analytics::{Observation, Recorder};

const QUEUE_SIZE: usize = 256;
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const WRITE_BATCH: usize = 64;

type Queue = Arc<Mutex<Option<mpsc::Sender<Observation>>>>;

pub struct Writer {
    repository: Arc<Repository>,
    queue: Queue,
    running: AsyncMutex<Option<Running>>,
}

struct Running {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CloseError {
    #[error("close analytics writer: observation drain did not complete")]
    Expired,
    #[error("close analytics writer: writer task panicked")]
    Panicked,
    #[error("close analytics writer: writer task was canceled")]
    Canceled,
}

impl Writer {
    pub fn start(repository: Arc<Repository>) -> Self {
        let (queue, observations) = mpsc::channel(QUEUE_SIZE);
        let (stop, stopped) = oneshot::channel();
        let queue = Arc::new(Mutex::new(Some(queue)));
        let pending = Pending {
            queue: Arc::clone(&queue),
            repository: Arc::clone(&repository),
            observations,
        };
        let task = tokio::spawn(drain(pending, stopped));
        Self {
            repository,
            queue,
            running: AsyncMutex::new(Some(Running {
                stop: Some(stop),
                task,
            })),
        }
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        let mut running = timeout_at(deadline, self.running.lock())
            .await
            .map_err(|_| CloseError::Expired)?;
        let Some(worker) = running.as_mut() else {
            return Ok(());
        };
        drop(self.queue().take());
        let joined = worker.join(deadline).await;
        let stopped = worker.stop.is_none();
        *running = None;
        drop(running);
        match joined {
            Err(error) if error.is_panic() => {
                drop(chatbot_platform::background::panic_message(
                    error.into_panic(),
                ));
                Err(CloseError::Panicked)
            }
            Err(_) => Err(CloseError::Canceled),
            Ok(()) if stopped => Err(CloseError::Expired),
            Ok(()) => Ok(()),
        }
    }

    fn queue(&self) -> MutexGuard<'_, Option<mpsc::Sender<Observation>>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Running {
    async fn join(&mut self, deadline: Instant) -> Result<(), JoinError> {
        if self.stop.is_some()
            && let Ok(joined) = timeout_at(deadline, &mut self.task).await
        {
            joined
        } else {
            if let Some(stop) = self.stop.take() {
                stop.send(()).ok();
            }
            (&mut self.task).await
        }
    }
}

impl Recorder for Writer {
    fn record(&self, observation: Observation) {
        let queued = self
            .queue()
            .as_ref()
            .is_some_and(|queue| queue.try_send(observation).is_ok());
        if !queued {
            self.repository.count_recording_error();
        }
    }
}

struct Pending {
    queue: Queue,
    repository: Arc<Repository>,
    observations: mpsc::Receiver<Observation>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        drop(
            self.queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        while self.observations.try_recv().is_ok() {
            self.repository.count_recording_error();
        }
    }
}

async fn drain(mut pending: Pending, mut stopped: oneshot::Receiver<()>) {
    loop {
        let mut batch = Vec::with_capacity(WRITE_BATCH);
        let received = tokio::select! {
            biased;
            _ = &mut stopped => return,
            received = pending.observations.recv_many(&mut batch, WRITE_BATCH) => received,
        };
        if received == 0 {
            return;
        }
        pending
            .repository
            .persist_batch(batch, Instant::now() + WRITE_TIMEOUT)
            .await;
    }
}
