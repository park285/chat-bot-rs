use std::pin::Pin;
use std::sync::Arc;

use chatbot_admin::audit::{self, AuditLog, ListOptions, ListPage};
use chatbot_admin::{
    AnalyticsSource, AuditTrail, Authorizer, Backend, DependencySnapshot, Handler, Role,
    RuntimeSummary, SessionTargets, StatusResponse, StatusSource, Target, TargetError,
};
use chatbot_platform::analytics::{ReadError, Repository, Snapshot, Window};
use chatbot_platform::observability::Metrics;
use chatbot_state::session::Session;
use http::{HeaderMap, Request, Response, StatusCode};
use tokio_util::bytes::Bytes;

use super::readiness::Readiness;
use super::response;

pub(super) type Routed<'a> = Pin<Box<dyn Future<Output = Response<Bytes>> + Send + 'a>>;

pub(super) trait Routes: Send + Sync {
    fn route(&self, request: Request<Bytes>) -> Routed<'_>;
}

impl<B: Backend + 'static> Routes for Handler<B> {
    fn route(&self, request: Request<Bytes>) -> Routed<'_> {
        Box::pin(async move { self.handle(request).await })
    }
}

pub(super) struct Shared {
    pub readiness: Arc<Readiness>,
    pub audit: AuditLog,
    pub analytics: Arc<Repository>,
    pub metrics: Arc<Metrics>,
}

type Build = Box<dyn FnOnce(Shared) -> Arc<dyn Routes> + Send>;

pub struct Admin {
    authorizer: Arc<Authorizer>,
    runtime: RuntimeSummary,
    build: Build,
}

impl Admin {
    pub fn new<T: SessionTargets + 'static>(
        authorizer: Arc<Authorizer>,
        runtime: RuntimeSummary,
        sessions: T,
    ) -> Self {
        let (handler_authorizer, summary) = (Arc::clone(&authorizer), runtime.clone());
        let build: Build = Box::new(move |shared: Shared| {
            let console = Console {
                readiness: shared.readiness,
                sessions,
                audit: shared.audit,
                analytics: shared.analytics,
            };
            Arc::new(
                Handler::new(handler_authorizer, summary, console).with_metrics(shared.metrics),
            )
        });
        Self {
            authorizer,
            runtime,
            build,
        }
    }

    pub(super) fn mount(self, shared: Shared) -> Mounted {
        let (readiness, metrics) = (Arc::clone(&shared.readiness), Arc::clone(&shared.metrics));
        Mounted {
            authorizer: self.authorizer,
            runtime: self.runtime,
            readiness,
            metrics,
            routes: (self.build)(shared),
        }
    }
}

pub(super) struct Mounted {
    authorizer: Arc<Authorizer>,
    runtime: RuntimeSummary,
    readiness: Arc<Readiness>,
    metrics: Arc<Metrics>,
    routes: Arc<dyn Routes>,
}

impl Mounted {
    pub(super) fn admit(&self, headers: &HeaderMap) -> Result<(), Response<Bytes>> {
        self.authorizer.admit(headers, Role::Viewer).map(drop)
    }

    pub(super) async fn route(&self, request: Request<Bytes>) -> Response<Bytes> {
        self.routes.route(request).await
    }

    pub(super) async fn ready_runtime(&self, headers: &HeaderMap) -> Response<Bytes> {
        if let Err(denied) = self.admit(headers) {
            return denied;
        }
        let snapshot = self.readiness.snapshot().await;
        let runtime = self
            .runtime
            .clone()
            .with_draw_counters(self.metrics.draw_counters());
        let status = if snapshot.problems.is_empty() {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        let body = StatusResponse::new(&snapshot, runtime);
        match serde_json::to_vec(&body) {
            Ok(encoded) => response::json(status, encoded),
            Err(error) => {
                tracing::error!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "app_json_encode_failed"
                );
                response::status_only(status)
            }
        }
    }
}

struct Console<T> {
    readiness: Arc<Readiness>,
    sessions: T,
    audit: AuditLog,
    analytics: Arc<Repository>,
}

impl<T: Send + Sync> StatusSource for Console<T> {
    async fn dependency_status(&self) -> DependencySnapshot {
        self.readiness.snapshot().await
    }
}

impl<T: SessionTargets> SessionTargets for Console<T> {
    fn load_session_target(
        &self,
        target: &Target,
    ) -> impl Future<Output = Result<Option<Session>, TargetError>> + Send {
        self.sessions.load_session_target(target)
    }

    fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), TargetError>> + Send {
        self.sessions.reset_session_target(target, event)
    }
}

impl<T: Send + Sync> AuditTrail for Console<T> {
    fn append_audit(
        &self,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), audit::Error>> + Send {
        self.audit.append(event)
    }

    fn list_audit(
        &self,
        options: ListOptions,
    ) -> impl Future<Output = Result<ListPage, audit::Error>> + Send {
        self.audit.list(options)
    }
}

impl<T: Send + Sync> AnalyticsSource for Console<T> {
    fn read_analytics(
        &self,
        window: Window,
    ) -> impl Future<Output = Result<Snapshot, ReadError>> + Send {
        self.analytics.read(window)
    }
}
