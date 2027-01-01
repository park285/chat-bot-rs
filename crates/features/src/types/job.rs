use chatbot_inbox::{Outcome, Processing};

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use super::{context::MessageContext, execution_partition::ExecutionLane};

pub type JobFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
pub type JobRun = Box<dyn FnOnce(MessageContext) -> JobFuture<()> + Send>;
pub type JobSettle = Box<dyn FnOnce(MessageContext, JobOutcome) -> JobFuture<Outcome> + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum JobOutcome {
    Success,
    Rejected,
    Stale,
    Panic,
    Shutdown,
    Timeout,
    Canceled,
}

impl From<JobOutcome> for Outcome {
    fn from(outcome: JobOutcome) -> Self {
        match outcome {
            JobOutcome::Success => Self::Success,
            JobOutcome::Rejected => Self::Rejected,
            JobOutcome::Stale => Self::Stale,
            JobOutcome::Panic => Self::Panic,
            JobOutcome::Shutdown => Self::Shutdown,
            JobOutcome::Timeout => Self::Timeout,
            JobOutcome::Canceled => Self::Canceled,
        }
    }
}

pub struct PaidWork {
    _slot: Box<dyn Send + Sync>,
}

impl PaidWork {
    #[must_use]
    pub fn new(slot: impl Send + Sync + 'static) -> Self {
        Self {
            _slot: Box::new(slot),
        }
    }
}

impl fmt::Debug for PaidWork {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PaidWork")
    }
}

pub struct ChildJob {
    pub kind: &'static str,
    pub timeout: Duration,
    pub max_queue_age: Duration,
    pub paid_work: Option<PaidWork>,
    pub run: JobRun,
    pub settle: JobSettle,
}

impl fmt::Debug for ChildJob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChildJob")
            .field("kind", &self.kind)
            .field("timeout", &self.timeout)
            .field("max_queue_age", &self.max_queue_age)
            .field("paid_work", &self.paid_work.is_some())
            .finish_non_exhaustive()
    }
}

pub trait JobRuntime: Sync {
    fn acquire_paid_work(
        &self,
        meta: &MessageContext,
        lane: ExecutionLane,
    ) -> impl Future<Output = Option<PaidWork>> + Send;

    fn enqueue(
        &self,
        processing: &Processing,
        meta: &MessageContext,
        job: ChildJob,
    ) -> impl Future<Output = bool> + Send;
}
