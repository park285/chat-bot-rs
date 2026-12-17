use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_platform::errorchain::Chain;
use chatbot_platform::observability::{Event, Metrics};
use thiserror::Error;
use tokio::time::Instant;

pub const PRUNE_INTERVAL: Duration = Duration::from_hours(1);
pub const MAX_PRUNE_BATCH: usize = 1000;
pub const MAX_PRUNE_ROUNDS: usize = 4;
const SECONDS_PER_DAY: u64 = 86_400;

pub type PruneError = Box<dyn std::error::Error + Send + Sync>;
pub type PruneFuture = Pin<Box<dyn Future<Output = Result<usize, PruneError>> + Send>>;
type Prune = Box<dyn Fn(SystemTime, usize, Instant) -> PruneFuture + Send + Sync>;

pub struct Target {
    name: &'static str,
    prune: Prune,
}

impl Target {
    pub fn new<F, R>(name: &'static str, prune: F) -> Self
    where
        F: Fn(SystemTime, usize, Instant) -> R + Send + Sync + 'static,
        R: Future<Output = Result<usize, PruneError>> + Send + 'static,
    {
        Self {
            name,
            prune: Box::new(move |before, limit, deadline| {
                Box::pin(prune(before, limit, deadline))
            }),
        }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }
}

impl fmt::Debug for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Target").field(&self.name).finish()
    }
}

#[derive(Debug, Default)]
pub struct Rotation {
    targets: Vec<Target>,
    cursor: AtomicUsize,
}

impl Rotation {
    pub const fn new(targets: Vec<Target>) -> Self {
        Self {
            targets,
            cursor: AtomicUsize::new(0),
        }
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.targets.iter().map(Target::name).collect()
    }

    fn order(&self) -> impl Iterator<Item = usize> + use<> {
        let len = self.targets.len();
        let start = self.next_start();
        (0..len).map(move |offset| (start + offset) % len)
    }

    fn next_start(&self) -> usize {
        let len = self.targets.len();
        if len == 0 {
            return 0;
        }
        let advanced = self
            .cursor
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cursor| {
                Some((cursor + 1) % len)
            });
        match advanced {
            Ok(previous) | Err(previous) => previous % len,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PolicyError {
    #[error("question usage retention days must be positive and representable")]
    RetentionDays,
    #[error("question usage prune timeout must be positive")]
    PassTimeout,
    #[error("question usage prune interval must be positive")]
    Interval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    retention: Duration,
    pass_timeout: Duration,
    interval: Duration,
}

impl Policy {
    pub fn new(retention_days: u64, pass_timeout: Duration) -> Result<Self, PolicyError> {
        let retention = retention_days
            .checked_mul(SECONDS_PER_DAY)
            .filter(|_| retention_days > 0)
            .map(Duration::from_secs)
            .ok_or(PolicyError::RetentionDays)?;
        if pass_timeout.is_zero() {
            return Err(PolicyError::PassTimeout);
        }
        Ok(Self {
            retention,
            pass_timeout,
            interval: PRUNE_INTERVAL,
        })
    }

    pub const fn with_interval(self, interval: Duration) -> Result<Self, PolicyError> {
        if interval.is_zero() {
            return Err(PolicyError::Interval);
        }
        Ok(Self { interval, ..self })
    }

    pub const fn interval(&self) -> Duration {
        self.interval
    }

    fn boundary(&self, now: SystemTime) -> SystemTime {
        now.checked_sub(self.retention)
            .map_or(UNIX_EPOCH, |boundary| boundary.max(UNIX_EPOCH))
    }
}

pub trait SaturationObserver: Send + Sync {
    fn prune_saturated(&self);
}

impl SaturationObserver for Metrics {
    fn prune_saturated(&self) {
        self.count(Event::QuestionUsagePruneSaturated);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetFailure {
    pub target: &'static str,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassReport {
    pub calls: usize,
    pub rounds: usize,
    pub saturated: Vec<&'static str>,
    pub failures: Vec<TargetFailure>,
    pub expired: bool,
}

pub struct Retention {
    rotation: Rotation,
    policy: Policy,
    observer: Arc<dyn SaturationObserver>,
}

impl Retention {
    pub fn new(rotation: Rotation, policy: Policy, observer: Arc<dyn SaturationObserver>) -> Self {
        Self {
            rotation,
            policy,
            observer,
        }
    }

    pub const fn policy(&self) -> Policy {
        self.policy
    }

    pub async fn run_pass(&self, now: SystemTime) -> PassReport {
        let mut pass = Pass {
            retention: self,
            before: self.policy.boundary(now),
            deadline: Instant::now() + self.policy.pass_timeout,
            pending: vec![true; self.rotation.targets.len()],
            report: PassReport::default(),
        };
        while pass.report.rounds < MAX_PRUNE_ROUNDS && pass.round().await {}
        let report = pass.finish();
        self.observe(&report);
        report
    }

    fn observe(&self, report: &PassReport) {
        for failure in &report.failures {
            tracing::warn!(domain = failure.target, error = %failure.error, "question_usage_prune_failed");
        }
        if report.expired {
            tracing::warn!(
                error = "prune pass deadline expired",
                "question_usage_prune_failed"
            );
        }
        if !report.saturated.is_empty() {
            self.observer.prune_saturated();
            tracing::warn!(
                batches = MAX_PRUNE_ROUNDS,
                batch_size = MAX_PRUNE_BATCH,
                domains = ?report.saturated,
                "question_usage_prune_saturated"
            );
        }
    }
}

impl fmt::Debug for Retention {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Retention")
            .field("rotation", &self.rotation)
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

struct Pass<'a> {
    retention: &'a Retention,
    before: SystemTime,
    deadline: Instant,
    pending: Vec<bool>,
    report: PassReport,
}

impl Pass<'_> {
    async fn round(&mut self) -> bool {
        self.report.rounds += 1;
        for index in self.retention.rotation.order() {
            if !self.pending[index] {
                continue;
            }
            if Instant::now() >= self.deadline {
                self.report.expired = true;
                return false;
            }
            self.prune(index).await;
        }
        self.pending.contains(&true)
    }

    async fn prune(&mut self, index: usize) {
        let target = &self.retention.rotation.targets[index];
        self.report.calls += 1;
        match (target.prune)(self.before, MAX_PRUNE_BATCH, self.deadline).await {
            Ok(deleted) => self.pending[index] = deleted >= MAX_PRUNE_BATCH,
            Err(error) => {
                self.pending[index] = false;
                self.report.failures.push(TargetFailure {
                    target: target.name,
                    error: Chain(&*error).to_string(),
                });
            }
        }
    }

    fn finish(mut self) -> PassReport {
        if !self.report.expired {
            self.report.saturated = self
                .retention
                .rotation
                .targets
                .iter()
                .zip(&self.pending)
                .filter(|(_, pending)| **pending)
                .map(|(target, _)| target.name)
                .collect();
        }
        self.report
    }
}
