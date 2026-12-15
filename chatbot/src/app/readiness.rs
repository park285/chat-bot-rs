use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http::{Response, StatusCode};
use tokio::time::Instant;
use tokio_util::bytes::Bytes;

use super::response;
use crate::platform::health::{
    Dependency, DependencyFuture, DependencySnapshot, ProbeError, log_iris_failure,
    probe_dependencies, ready_status_text,
};
use crate::storage::statedb::StateDb;

pub(super) const WEBHOOK_INBOX: &str = "webhook-inbox";
pub(super) const READY_CACHE: &str = "ready-cache";

pub(super) type Problems = Vec<&'static str>;
pub(super) type RuntimeFailure = Box<dyn Fn() -> bool + Send + Sync>;

impl Dependency for crate::platform::valkey::Valkey {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        Box::pin(async move { Self::ping(self).await.map_err(ProbeError::from) })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        Box::pin(async {})
    }
}

impl Dependency for iris_client::Client {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        Box::pin(async move {
            if self.base_url().starts_with("http:") {
                return Err(ProbeError::from(iris_client::Error::from_kind(
                    iris_client::ErrorKind::Http1ProbeOnly,
                )));
            }
            Self::ping(self).await.map_err(ProbeError::from)
        })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        Box::pin(Self::close(self))
    }
}

pub struct Origin(pub Arc<StateDb>);

impl Dependency for Origin {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>> {
        Box::pin(async move {
            self.0
                .read_origin()
                .await
                .map(drop)
                .map_err(ProbeError::from)
        })
    }

    fn close(&self) -> DependencyFuture<'_, ()> {
        Box::pin(async {})
    }
}

pub(super) struct Checks {
    pub valkey: Option<Arc<dyn Dependency>>,
    pub iris: Option<Arc<dyn Dependency>>,
    pub state: Arc<dyn Dependency>,
    pub runtime_failed: RuntimeFailure,
}

impl Checks {
    pub(super) fn state(db: Arc<StateDb>) -> Arc<dyn Dependency> {
        Arc::new(Origin(db))
    }
}

pub(super) struct Readiness {
    checks: Checks,
    iris: IrisState,
    cache: ReadyCache,
    refresh: tokio::sync::Mutex<()>,
    timeout: Duration,
}

impl Readiness {
    pub(super) fn new(checks: Checks, cache_ttl: Duration, timeout: Duration) -> Self {
        Self {
            checks,
            iris: IrisState::default(),
            cache: ReadyCache::new(cache_ttl),
            refresh: tokio::sync::Mutex::new(()),
            timeout,
        }
    }

    pub(super) async fn evaluate(&self) -> Problems {
        let deadline = Instant::now() + self.timeout;
        let probed = probe_dependencies(
            deadline,
            self.checks.valkey.as_deref(),
            self.checks.iris.as_deref(),
            &*self.checks.state,
        )
        .await;
        if self.checks.iris.is_some() {
            match &probed.iris {
                Ok(()) => {
                    self.iris.record_success();
                }
                Err(error) => {
                    self.iris.record_failure(&**error);
                }
            }
        }
        probed.problems()
    }

    async fn refresh(&self, force: bool) -> Problems {
        let (permit, force) = match self.refresh.try_lock() {
            Ok(permit) => (permit, force),
            Err(_) => (self.refresh.lock().await, false),
        };
        if !force && let Some(problems) = self.cache.load(Instant::now()) {
            return problems;
        }
        let problems = self.evaluate().await;
        self.cache.store(Instant::now(), &problems);
        drop(permit);
        problems
    }

    pub(super) async fn cached(&self) -> Problems {
        let problems = match self.cache.load(Instant::now()) {
            Some(problems) => problems,
            None => self.refresh(false).await,
        };
        self.with_runtime(problems)
    }

    pub(super) async fn snapshot(&self) -> DependencySnapshot {
        DependencySnapshot::from_problems(self.cached().await)
    }

    pub(super) fn public(&self) -> Problems {
        self.cache
            .load(Instant::now())
            .map_or_else(|| vec![READY_CACHE], |problems| self.with_runtime(problems))
    }

    pub(super) async fn warm(&self) {
        self.refresh(true).await;
    }

    fn with_runtime(&self, mut problems: Problems) -> Problems {
        if (self.checks.runtime_failed)() && !problems.contains(&WEBHOOK_INBOX) {
            problems.push(WEBHOOK_INBOX);
        }
        problems
    }
}

pub(super) fn respond(problems: &[&str]) -> Response<Bytes> {
    let text = ready_status_text(problems);
    let status = if problems.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    response::json(status, format!("{{\"status\":\"{text}\"}}"))
}

pub(super) const fn warm_interval(ttl: Duration) -> Duration {
    match ttl.checked_div(2) {
        Some(half) if !half.is_zero() => half,
        _ => ttl,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct IrisOutage {
    failing: bool,
    failures: u64,
}

#[derive(Default)]
pub(super) struct IrisState(Mutex<IrisOutage>);

impl IrisState {
    fn lock(&self) -> MutexGuard<'_, IrisOutage> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn record_failure(
        &self,
        error: &(dyn std::error::Error + Send + Sync + 'static),
    ) -> bool {
        let mut outage = self.lock();
        outage.failures += 1;
        if outage.failing {
            return false;
        }
        outage.failing = true;
        drop(outage);
        log_iris_failure(error);
        true
    }

    pub(super) fn record_success(&self) -> Option<u64> {
        let mut outage = self.lock();
        if !outage.failing {
            return None;
        }
        let failed = outage.failures;
        *outage = IrisOutage::default();
        drop(outage);
        tracing::info!(failed_probes = failed, "iris_ready_probe_recovered");
        Some(failed)
    }
}

type Entry = Option<(Instant, Problems)>;

pub(super) struct ReadyCache {
    ttl: Duration,
    entry: Mutex<Entry>,
}

impl ReadyCache {
    pub(super) const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: Mutex::new(None),
        }
    }

    pub(super) fn load(&self, now: Instant) -> Option<Problems> {
        self.entry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(expires_at, _)| now <= *expires_at)
            .map(|(_, problems)| problems.clone())
    }

    pub(super) fn store(&self, now: Instant, problems: &[&'static str]) {
        *self.entry.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((now + self.ttl, problems.to_vec()));
    }
}
