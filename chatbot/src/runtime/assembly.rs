use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use chatbot_admin::audit::AuditLog;
use chatbot_admin::{Authorizer, SessionTargets};
use chatbot_analytics_store as analytics;
use chatbot_commands::question::{Rotation, state_targets};
use chatbot_features::userlock::InMemoryLocker;
use chatbot_inbox::Dispatcher;
use chatbot_mentioninbox::{RepositoryMetrics, StateRepository};
use chatbot_observability::Metrics;
use chatbot_observability::analytics::Recorder;
use chatbot_provider::config::Config;
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::webhook_inbox::RecoveryReconciler;
use chatbot_valkey::Valkey;
use envutil::Env;
use workercontract::Registration;

use super::assets::Assets;
use super::clients::{self, Clients};
use super::error::StageError;
use crate::app::{Admin, Drain};

pub type AssemblyError = Box<dyn std::error::Error + Send + Sync>;

pub trait Assembly: Send {
    type Dispatcher: Dispatcher + 'static;

    fn assemble(
        self,
        foundation: &Foundation,
    ) -> impl Future<Output = Result<Core<Self::Dispatcher>, AssemblyError>> + Send;
}

pub struct Core<D> {
    pub dispatcher: Arc<D>,
    pub reconciler: Arc<dyn RecoveryReconciler>,
    pub workers: Vec<Registration>,
    pub admin: Option<Admin>,
    pub session_locker: Option<InMemoryLocker>,
    pub drains: Vec<Drain>,
}

pub struct Foundation {
    pub config: Arc<Config>,
    pub db: Arc<StateDb>,
    pub valkey: Valkey,
    pub metrics: Arc<Metrics>,
    pub analytics: Arc<analytics::Repository>,
    pub writer: Arc<analytics::Writer>,
    pub audit: AuditLog,
    pub authorizer: Arc<Authorizer>,
    pub mentions: Arc<StateRepository>,
    pub assets: Assets,
    pub clients: Clients,
}

pub(super) struct Base {
    pub config: Arc<Config>,
    pub db: Arc<StateDb>,
    pub valkey: Valkey,
    pub metrics: Arc<Metrics>,
}

impl Foundation {
    pub(super) async fn build(
        base: Base,
        assets: Assets,
        env: &Env,
    ) -> Result<Self, (Base, StageError)> {
        let analytics = Arc::new(analytics::Repository::new(Arc::clone(&base.db)));
        let writer = Arc::new(analytics::Writer::start(Arc::clone(&analytics)));
        let recorder: Arc<dyn Recorder> = writer.clone();
        let credentials = env.var_os(clients::CREDENTIALS_ENV).map(PathBuf::from);
        let clients = match Clients::build(&base.config, &base.metrics, recorder, credentials).await
        {
            Ok(clients) => clients,
            Err(error) => {
                let mut error = StageError::wrap(
                    "build bot service",
                    StageError::wrap("build boundary clients", error),
                );
                let deadline = tokio::time::Instant::now() + base.config.workers.shutdown_timeout;
                if let Err(close) = writer.close(deadline).await {
                    error = error.with_note(Box::new(close));
                }
                return Err((base, error));
            }
        };
        let Base {
            config,
            db,
            valkey,
            metrics,
        } = base;
        let admin = &config.admin;
        let mention_metrics: Arc<dyn RepositoryMetrics> = metrics.clone();
        Ok(Self {
            audit: AuditLog::new(
                Arc::clone(&db),
                admin.audit_max_entries,
                admin.audit_retention,
            ),
            authorizer: Arc::new(super::admin::authorizer(admin)),
            mentions: Arc::new(StateRepository::new(Arc::clone(&db), mention_metrics)),
            config,
            db,
            valkey,
            metrics,
            analytics,
            writer,
            assets,
            clients,
        })
    }

    pub fn admin<T: SessionTargets + 'static>(&self, sessions: T) -> Option<Admin> {
        self.config.admin.enabled.then(|| {
            Admin::new(
                Arc::clone(&self.authorizer),
                super::admin::summary(&self.config),
                sessions,
            )
        })
    }

    pub fn usage_rotation(&self) -> Rotation {
        Rotation::new(state_targets(&self.db))
    }
}
