use std::cell::Cell;
use std::fmt;
use std::future::{Future, poll_fn};
use std::mem::DropGuard;
use std::pin::{Pin, pin};
use std::task::Poll;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

use super::{ExecutionLane, MessageContext};
use crate::inbox::{Outcome, Processing};

pub type JobFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
pub type JobRun = Box<dyn FnOnce(MessageContext) -> JobFuture<()> + Send>;
pub type JobSettle = Box<dyn FnOnce(MessageContext, JobOutcome) -> JobFuture<Outcome> + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JobOutcome {
    Success,
    Rejected,
    Stale,
    Panic,
    Shutdown,
    Timeout,
    Canceled,
}

impl JobOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Rejected => "rejected",
            Self::Stale => "stale",
            Self::Panic => "panic",
            Self::Shutdown => "shutdown",
            Self::Timeout => "timeout",
            Self::Canceled => "canceled",
        }
    }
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

pub struct Finalization {
    deadline: Instant,
    writes: Cell<usize>,
}

tokio::task_local! {
    static SETTLEMENT: Finalization;
}

impl Finalization {
    pub(crate) fn deadline() -> Option<Instant> {
        SETTLEMENT.try_with(|state| state.deadline).ok()
    }

    pub(crate) async fn commit<T>(write: impl Future<Output = T>) -> T {
        let _active = SETTLEMENT.try_with(|state| {
            state.writes.update(|writes| writes + 1);
            DropGuard::new((), |()| {
                SETTLEMENT
                    .try_with(|state| state.writes.update(|writes| writes - 1))
                    .ok();
            })
        });
        write.await
    }

    fn writing() -> bool {
        SETTLEMENT.with(|state| state.writes.get() > 0)
    }

    pub(crate) async fn run(
        deadline: Instant,
        work: impl Future<Output = Outcome>,
    ) -> Option<Outcome> {
        let state = Self {
            deadline,
            writes: Cell::new(0),
        };
        SETTLEMENT
            .scope(state, async move {
                let mut work = pin!(work);
                if let Ok(result) = timeout_at(deadline, &mut work).await {
                    return Some(result);
                }
                if !Self::writing() {
                    return None;
                }
                poll_fn(|cx| match work.as_mut().poll(cx) {
                    Poll::Pending if !Self::writing() => Poll::Ready(None),
                    next => next.map(Some),
                })
                .await
            })
            .await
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
