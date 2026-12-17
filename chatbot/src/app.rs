mod address;
mod assemble;
mod auth;
mod background;
mod close;
mod console;
mod error;
mod ingress;
mod inputs;
mod listener;
mod loops;
mod metrics;
mod readiness;
mod response;
mod routes;
mod serve;
mod settings;
#[cfg(test)]
pub(crate) mod tests;

use std::net::SocketAddr;
use std::sync::Arc;

use chatbot_admin::audit::AuditLog;
use chatbot_features::userlock::InMemoryLocker;
use chatbot_platform::analytics;
use chatbot_platform::observability::Metrics;
use chatbot_state::inbox::{Dispatcher, Inbox};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::webhook_inbox::{AdmissionRecorder, RecoveryReconciler};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use workercontract::{ProfileFileChecker, RegistryBuilder};

pub use chatbot_platform::health::{Dependency, DependencyFuture, ProbeError};
pub use close::{CloseError, CloseFailure};
pub use console::Admin;
pub use error::{BindError, CleanupFailure, RunError, RunFailure, StartError, StartFailure};
pub use inputs::{Drain, DrainFuture, MentionPrune, Sampler};
pub use readiness::Origin;
pub use settings::{Metrics as MetricsSettings, Settings};

pub struct Parts<D> {
    pub db: Arc<StateDb>,
    pub dispatcher: Arc<D>,
    pub reconciler: Arc<dyn RecoveryReconciler>,
    pub analytics: Arc<analytics::Repository>,
    pub writer: Arc<analytics::Writer>,
    pub registry: RegistryBuilder,
    pub checker: Arc<ProfileFileChecker>,
    pub audit: AuditLog,
    pub iris: Option<Arc<dyn Dependency>>,
    pub valkey: Option<Arc<dyn Dependency>>,
    pub metrics: Arc<Metrics>,
    pub admin: Option<Admin>,
    pub sampler: Option<Sampler>,
    pub mention_prune: Option<MentionPrune>,
    pub admission: Option<Arc<dyn AdmissionRecorder>>,
    pub session_locker: Option<InMemoryLocker>,
    pub drains: Vec<Drain>,
}

pub struct App {
    settings: Settings,
    ingress: Arc<ingress::Ingress>,
    diagnostics: Arc<listener::Diagnostics>,
    servers: Arc<serve::Servers>,
    inbox: Inbox,
    plan: close::Plan,
    runtime: CancellationToken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addresses {
    pub h3: SocketAddr,
    pub metrics: Option<SocketAddr>,
}

impl App {
    pub async fn start<D: Dispatcher>(
        parts: Parts<D>,
        settings: Settings,
    ) -> Result<Self, StartError> {
        assemble::start(parts, settings).await
    }

    pub async fn listen(&self) -> Result<Addresses, RunError> {
        serve::listen(self).await
    }

    pub async fn wait(&self, shutdown: impl Future<Output = ()> + Send) -> Result<(), RunError> {
        serve::wait(self, shutdown).await
    }

    pub async fn run(&self, shutdown: impl Future<Output = ()> + Send) -> Result<(), RunError> {
        self.listen().await?;
        self.wait(shutdown).await
    }

    pub async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        self.plan.close(deadline).await
    }

    pub fn close_deadline(&self) -> Instant {
        Instant::now() + self.settings.close_budget()
    }
}
