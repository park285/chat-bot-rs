use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub type ProbeError = Box<dyn std::error::Error + Send + Sync>;
pub type DependencyFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub trait Dependency: Send + Sync {
    fn ping(&self) -> DependencyFuture<'_, Result<(), ProbeError>>;

    fn close(&self) -> DependencyFuture<'_, ()>;
}

impl Dependency for crate::valkey::Valkey {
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

pub const VALKEY: &str = "valkey";
pub const IRIS: &str = "iris";
pub const STATE_DB: &str = "state-db";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DependencyStatus {
    pub valkey: bool,
    #[serde(rename = "stateDB")]
    pub state_db: bool,
    pub iris: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DependencySnapshot {
    pub dependencies: DependencyStatus,
    pub problems: Vec<&'static str>,
}

impl DependencySnapshot {
    pub fn from_problems(problems: Vec<&'static str>) -> Self {
        Self {
            dependencies: DependencyStatus {
                valkey: !problems.contains(&VALKEY),
                state_db: !problems.contains(&STATE_DB),
                iris: !problems.contains(&IRIS),
            },
            problems,
        }
    }

    pub const fn status_text(&self) -> &'static str {
        ready_status_text(self.problems.as_slice())
    }
}

pub const fn ready_status_text(problems: &[&str]) -> &'static str {
    if problems.is_empty() {
        "ready"
    } else {
        "degraded"
    }
}

pub trait StatusSource: Send + Sync {
    fn dependency_status(&self) -> impl Future<Output = DependencySnapshot> + Send;
}

type Cached = Option<(Instant, DependencySnapshot)>;

#[derive(Debug, Error)]
#[error("ready probe deadline exceeded")]
struct Expired;

pub struct Probed {
    pub valkey: Result<(), ProbeError>,
    pub iris: Result<(), ProbeError>,
    pub state: Result<(), ProbeError>,
}

impl Probed {
    pub fn problems(&self) -> Vec<&'static str> {
        [
            (VALKEY, &self.valkey),
            (IRIS, &self.iris),
            (STATE_DB, &self.state),
        ]
        .into_iter()
        .filter(|(_, outcome)| outcome.is_err())
        .map(|(name, _)| name)
        .collect()
    }
}

pub async fn probe_dependencies(
    deadline: Instant,
    valkey: Option<&dyn Dependency>,
    iris: Option<&dyn Dependency>,
    state: &dyn Dependency,
) -> Probed {
    let (valkey, iris, state) = tokio::join!(
        check(deadline, valkey),
        check(deadline, iris),
        check(deadline, Some(state))
    );
    Probed {
        valkey,
        iris,
        state,
    }
}

pub fn log_iris_failure(error: &(dyn std::error::Error + Send + Sync + 'static)) {
    tracing::warn!(
        error = error as &(dyn std::error::Error + 'static),
        "iris_ready_probe_failed"
    );
}

async fn check(deadline: Instant, dependency: Option<&dyn Dependency>) -> Result<(), ProbeError> {
    let Some(dependency) = dependency else {
        return Err(ProbeError::from(Expired));
    };
    if Instant::now() >= deadline {
        return Err(ProbeError::from(Expired));
    }
    tokio::time::timeout_at(deadline, dependency.ping())
        .await
        .unwrap_or_else(|_| Err(ProbeError::from(Expired)))
}

pub struct Probes {
    valkey: Option<Arc<dyn Dependency>>,
    iris: Option<Arc<dyn Dependency>>,
    state: Arc<dyn Dependency>,
    timeout: Duration,
    ttl: Duration,
    cached: Mutex<Cached>,
}

impl Probes {
    pub fn new(state: Arc<dyn Dependency>, timeout: Duration, ttl: Duration) -> Self {
        Self {
            valkey: None,
            iris: None,
            state,
            timeout,
            ttl,
            cached: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn with_valkey(mut self, valkey: Arc<dyn Dependency>) -> Self {
        self.valkey = Some(valkey);
        self
    }

    #[must_use]
    pub fn with_iris(mut self, iris: Arc<dyn Dependency>) -> Self {
        self.iris = Some(iris);
        self
    }

    async fn evaluate(&self) -> DependencySnapshot {
        let deadline = Instant::now() + self.timeout;
        let probed = probe_dependencies(
            deadline,
            self.valkey.as_deref(),
            self.iris.as_deref(),
            &*self.state,
        )
        .await;
        if self.iris.is_some()
            && let Err(error) = &probed.iris
        {
            log_iris_failure(&**error);
        }
        DependencySnapshot::from_problems(probed.problems())
    }
}

impl StatusSource for Probes {
    async fn dependency_status(&self) -> DependencySnapshot {
        let mut cached = self.cached.lock().await;
        let now = Instant::now();
        if let Some((expires_at, snapshot)) = cached.as_ref()
            && now <= *expires_at
        {
            return snapshot.clone();
        }
        let snapshot = self.evaluate().await;
        *cached = Some((Instant::now() + self.ttl, snapshot.clone()));
        snapshot
    }
}
