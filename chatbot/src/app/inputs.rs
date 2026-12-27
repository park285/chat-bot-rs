use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;

use chatbot_mentioninbox::{PruneSettings, StateRepository};
use chatbot_observability::Metrics;
use chatbot_observability::health::ProbeError;
use chatbot_platform::background::panic_message;
use chatbot_valkey::{InfoSource, run_sampler};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::close::Step;
use super::loops;

pub(super) type Quiesce = Box<dyn Fn() + Send + Sync>;

#[derive(Debug, thiserror::Error)]
#[error("close task panicked: {message}")]
struct CapturePanic {
    message: String,
    #[source]
    prior: Option<ProbeError>,
}

pub struct Drain {
    pub(super) step: Step,
    pub(super) quiesce: Option<Quiesce>,
}

impl Drain {
    pub fn new<F, R>(name: &'static str, close: F) -> Self
    where
        F: Fn(Instant) -> R + Send + Sync + 'static,
        R: Future<Output = Result<(), ProbeError>> + Send + 'static,
    {
        Self {
            step: Step::new(name, move |deadline| Box::pin(close(deadline))),
            quiesce: None,
        }
    }

    #[must_use]
    pub fn quiescing(mut self, quiesce: impl Fn() + Send + Sync + 'static) -> Self {
        self.quiesce = Some(Box::new(quiesce));
        self
    }

    pub(crate) const fn name(&self) -> &'static str {
        self.step.name
    }

    pub(crate) async fn close_after_start_failure(
        self,
        deadline: Instant,
    ) -> Result<(), ProbeError> {
        tokio::spawn(async move {
            let drain = self;
            let mut result = drain.step.close_startup(deadline).await;
            for dropped in [
                catch_unwind(AssertUnwindSafe(|| drop(drain.step))),
                catch_unwind(AssertUnwindSafe(|| drop(drain.quiesce))),
            ] {
                if let Err(panic) = dropped {
                    result = Err(Box::new(CapturePanic {
                        message: panic_message(panic),
                        prior: result.err(),
                    }));
                }
            }
            result
        })
        .await
        .map_err(super::close::join_error)?
    }

    pub(super) fn quiesce(&self) -> Result<(), ProbeError> {
        if let Some(quiesce) = &self.quiesce {
            catch_unwind(AssertUnwindSafe(quiesce))
                .map_err(|panic| format!("quiesce child jobs: {}", panic_message(panic)))?;
        }
        Ok(())
    }
}

pub(super) type SamplerFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
type Sample = Box<dyn FnOnce(Arc<Metrics>, CancellationToken) -> SamplerFuture + Send>;

pub struct Sampler(Sample);

impl Sampler {
    pub fn new<S: InfoSource + 'static>(source: Arc<S>) -> Self {
        Self(Box::new(move |metrics, cancel| {
            Box::pin(async move { run_sampler(&*source, &metrics, &cancel).await })
        }))
    }

    pub(super) fn run(self, metrics: Arc<Metrics>, cancel: CancellationToken) -> SamplerFuture {
        (self.0)(metrics, cancel)
    }
}

pub struct MentionPrune {
    pub repository: Arc<StateRepository>,
    pub settings: PruneSettings,
}

impl MentionPrune {
    pub(super) async fn run(self, cancel: CancellationToken) {
        loops::run_mention_prune(&self.repository, self.settings, cancel).await;
    }
}
