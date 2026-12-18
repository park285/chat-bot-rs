use std::sync::Arc;
use std::time::Duration;

use chatbot_provider::ai::{ContextWindowResolver, Generator};
use chatbot_provider::config;
use thiserror::Error;

use super::super::memoryv2::{MemoryGuard, PatchGenerationError, PatchGenerator};

const MAX_WORKERS: usize = 4096;
const MAX_QUEUE_SIZE: usize = 1_048_576;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionSettings {
    pub workers: usize,
    pub queue_size: usize,
    pub job_timeout: Duration,
    pub max_queue_age: Duration,
}

impl From<&config::Pool> for CompactionSettings {
    fn from(pool: &config::Pool) -> Self {
        Self {
            workers: pool.workers,
            queue_size: pool.queue_capacity,
            job_timeout: pool.attempt_timeout,
            max_queue_age: pool.max_queue_age,
        }
    }
}

pub struct MemoryOptions {
    pub generator: Option<Arc<dyn Generator>>,
    pub patch_model: String,
    pub default_model: String,
    pub patch_timeout: Duration,
    pub guard: Arc<dyn MemoryGuard>,
    pub context_windows: ContextWindowResolver,
    pub compaction: CompactionSettings,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("memoryv2 patch and compaction timeouts must be positive")]
    Timeouts,
    #[error("memoryv2 default model is required")]
    DefaultModel,
    #[error("configure compaction worker pool: compaction max queue age must be positive")]
    MaxQueueAge,
    #[error("configure compaction worker pool: workers must be in 1..4096")]
    Workers,
    #[error("configure compaction worker pool: queue size must be in 1..1048576")]
    QueueSize,
    #[error("create memory patch generator")]
    Generator(#[source] PatchGenerationError),
}

pub(super) struct Parts {
    pub(super) default_model: String,
    pub(super) patcher: Option<PatchGenerator>,
    pub(super) guard: Arc<dyn MemoryGuard>,
    pub(super) windows: ContextWindowResolver,
    pub(super) compaction: CompactionSettings,
}

impl MemoryOptions {
    pub(super) fn into_parts(self) -> Result<Parts, ConfigError> {
        let compaction = self.compaction;
        if self.patch_timeout.is_zero() || compaction.job_timeout.is_zero() {
            return Err(ConfigError::Timeouts);
        }
        let default_model = first_non_empty(&self.default_model, &self.patch_model).to_owned();
        if default_model.is_empty() {
            return Err(ConfigError::DefaultModel);
        }
        check_pool(compaction)?;
        let patcher = self
            .generator
            .map(|generator| {
                let model = first_non_empty(&self.patch_model, &default_model).to_owned();
                PatchGenerator::new(generator, model, self.patch_timeout)
            })
            .transpose()
            .map_err(ConfigError::Generator)?;
        Ok(Parts {
            default_model,
            patcher,
            guard: self.guard,
            windows: self.context_windows,
            compaction,
        })
    }
}

const fn check_pool(compaction: CompactionSettings) -> Result<(), ConfigError> {
    if compaction.max_queue_age.is_zero() {
        return Err(ConfigError::MaxQueueAge);
    }
    if compaction.workers == 0 || compaction.workers > MAX_WORKERS {
        return Err(ConfigError::Workers);
    }
    if compaction.queue_size == 0 || compaction.queue_size > MAX_QUEUE_SIZE {
        return Err(ConfigError::QueueSize);
    }
    Ok(())
}

pub(super) fn first_non_empty<'a>(primary: &'a str, fallback: &'a str) -> &'a str {
    let primary = primary.trim();
    if primary.is_empty() {
        fallback.trim()
    } else {
        primary
    }
}
