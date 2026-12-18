mod admission;
#[cfg(test)]
mod tests;

pub use admission::Refusal;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chatbot_features::types::{
    ExecutionLane, ExecutionPartition, ExecutionPartitionKey, MessageContext, PaidWork,
};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const DEFAULT_MAX_WAITERS: usize = 1;
pub const DEFAULT_WAIT: Duration = Duration::from_secs(2);
pub const DEFAULT_MAX_PARTITIONS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PaidWorkError {
    #[error("paid work execution lane mismatch: resolved={resolved} requested={requested}")]
    LaneMismatch {
        resolved: ExecutionLane,
        requested: ExecutionLane,
    },
    #[error("paid work user queue full")]
    QueueFull,
    #[error("paid work user wait timeout")]
    WaitTimeout,
    #[error("paid work partition table is full")]
    Saturated,
}

impl PaidWorkError {
    pub const fn is_contention(self) -> bool {
        matches!(self, Self::QueueFull | Self::WaitTimeout | Self::Saturated)
    }
}

pub fn partition_for(
    meta: &MessageContext,
    lane: ExecutionLane,
) -> Result<ExecutionPartition, PaidWorkError> {
    match &meta.execution_partition {
        Some(partition) if partition.lane() != lane => Err(PaidWorkError::LaneMismatch {
            resolved: partition.lane(),
            requested: lane,
        }),
        Some(partition) => Ok(partition.clone()),
        None => Ok(ExecutionPartition::resolve(
            &meta.user_id,
            &meta.room_id,
            &meta.thread_id,
            lane,
        )),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_waiters: usize,
    pub wait: Duration,
    pub max_partitions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_waiters: DEFAULT_MAX_WAITERS,
            wait: DEFAULT_WAIT,
            max_partitions: DEFAULT_MAX_PARTITIONS,
        }
    }
}

struct Slot {
    permit: Arc<Semaphore>,
    waiters: usize,
}

impl Slot {
    fn idle(&self) -> bool {
        self.waiters == 0 && self.permit.available_permits() == 1
    }
}

struct Table {
    limits: Limits,
    slots: Mutex<HashMap<ExecutionPartitionKey, Slot>>,
}

impl Table {
    fn slots(&self) -> MutexGuard<'_, HashMap<ExecutionPartitionKey, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn evict_if_idle(&self, key: &ExecutionPartitionKey) {
        let mut slots = self.slots();
        if slots.get(key).is_some_and(Slot::idle) {
            slots.remove(key);
        }
    }
}

enum Reservation {
    Held(OwnedSemaphorePermit),
    Queued(Arc<Semaphore>),
}

#[derive(Clone)]
pub struct Limiter {
    table: Arc<Table>,
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Limiter {
    pub fn new(limits: Limits) -> Self {
        Self {
            table: Arc::new(Table {
                limits,
                slots: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub async fn acquire(&self, partition: &ExecutionPartition) -> Result<PaidWork, PaidWorkError> {
        let key = partition.paid_work_key().clone();
        let reservation = self.reserve(&key)?;
        let permit = match reservation {
            Reservation::Held(permit) => permit,
            Reservation::Queued(permit) => {
                let waiter = Waiter {
                    table: &self.table,
                    key: &key,
                };
                let acquired =
                    tokio::time::timeout(self.table.limits.wait, permit.acquire_owned()).await;
                drop(waiter);
                match acquired {
                    Ok(Ok(permit)) => permit,
                    Ok(Err(_)) | Err(_) => return Err(PaidWorkError::WaitTimeout),
                }
            }
        };
        Ok(PaidWork::new(Held {
            permit: Some(permit),
            table: Arc::clone(&self.table),
            key,
        }))
    }

    fn reserve(&self, key: &ExecutionPartitionKey) -> Result<Reservation, PaidWorkError> {
        let limits = self.table.limits;
        let mut slots = self.table.slots();
        if !slots.contains_key(key) && slots.len() >= limits.max_partitions {
            return Err(PaidWorkError::Saturated);
        }
        let slot = slots.entry(key.clone()).or_insert_with(|| Slot {
            permit: Arc::new(Semaphore::new(1)),
            waiters: 0,
        });
        if let Ok(permit) = Arc::clone(&slot.permit).try_acquire_owned() {
            return Ok(Reservation::Held(permit));
        }
        if slot.waiters >= limits.max_waiters {
            return Err(PaidWorkError::QueueFull);
        }
        if limits.wait.is_zero() {
            return Err(PaidWorkError::WaitTimeout);
        }
        slot.waiters += 1;
        Ok(Reservation::Queued(Arc::clone(&slot.permit)))
    }

    pub fn partitions(&self) -> usize {
        self.table.slots().len()
    }
}

struct Waiter<'a> {
    table: &'a Table,
    key: &'a ExecutionPartitionKey,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        let mut slots = self.table.slots();
        if let Some(slot) = slots.get_mut(self.key) {
            slot.waiters = slot.waiters.saturating_sub(1);
            if slot.idle() {
                slots.remove(self.key);
            }
        }
    }
}

struct Held {
    permit: Option<OwnedSemaphorePermit>,
    table: Arc<Table>,
    key: ExecutionPartitionKey,
}

impl Drop for Held {
    fn drop(&mut self) {
        drop(self.permit.take());
        self.table.evict_if_idle(&self.key);
    }
}
