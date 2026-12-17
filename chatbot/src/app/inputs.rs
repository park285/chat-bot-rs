use std::pin::Pin;
use std::sync::Arc;

use chatbot_features::mentioninbox::{PruneSettings, StateRepository};
use chatbot_platform::health::ProbeError;
use chatbot_platform::observability::Metrics;
use chatbot_platform::valkey::{InfoSource, run_sampler};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::close::{Step, StepFuture};
use super::loops;

pub type DrainFuture = Pin<Box<dyn Future<Output = Result<(), ProbeError>> + Send>>;
type Close = Box<dyn Fn(Instant) -> DrainFuture + Send + Sync>;
pub(super) type Quiesce = Box<dyn Fn() + Send + Sync>;

pub struct Drain {
    name: &'static str,
    close: Close,
    quiesce: Option<Quiesce>,
}

impl Drain {
    pub fn new<F, R>(name: &'static str, close: F) -> Self
    where
        F: Fn(Instant) -> R + Send + Sync + 'static,
        R: Future<Output = Result<(), ProbeError>> + Send + 'static,
    {
        Self {
            name,
            close: Box::new(move |deadline| Box::pin(close(deadline))),
            quiesce: None,
        }
    }

    #[must_use]
    pub fn quiescing(mut self, quiesce: impl Fn() + Send + Sync + 'static) -> Self {
        self.quiesce = Some(Box::new(quiesce));
        self
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), ProbeError> {
        (self.close)(deadline).await
    }

    pub(super) fn quiesce(&self) {
        if let Some(quiesce) = &self.quiesce {
            quiesce();
        }
    }

    pub(super) fn into_parts(self) -> (Option<Quiesce>, Step) {
        let Self {
            name,
            close,
            quiesce,
        } = self;
        let step = Step::new(name, move |deadline| -> StepFuture {
            let closing = close(deadline);
            Box::pin(closing)
        });
        (quiesce, step)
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
