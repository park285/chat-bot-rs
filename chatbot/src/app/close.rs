use std::fmt;
use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

use super::background::{BackgroundLoop, LoopTimeout};

pub(super) type StepError = Box<dyn std::error::Error + Send + Sync>;
pub(super) type StepFuture = Pin<Box<dyn Future<Output = Result<(), StepError>> + Send>>;
type CloseFn = Arc<dyn Fn(Instant) -> StepFuture + Send + Sync>;

#[derive(Clone, Copy)]
enum Stage {
    Ingress(Instant),
    Admission,
    Quiesce,
    Workers,
    Signal,
    Finalize,
    Resources,
}

impl Stage {
    const fn label(self) -> &'static str {
        match self {
            Self::Ingress(_) => "stop ingress",
            Self::Admission => "stop webhook admission",
            Self::Quiesce | Self::Workers | Self::Signal => "stop workers",
            Self::Finalize => "finish worker outputs",
            Self::Resources => "close runtime resources",
        }
    }
}

enum Progress {
    Idle,
    Running {
        task: JoinHandle<Result<(), StepError>>,
        provisional: bool,
    },
    Done,
}

pub(super) struct Step {
    pub(super) name: &'static str,
    progress: Mutex<Progress>,
    close: CloseFn,
}

impl Step {
    pub(super) fn new(
        name: &'static str,
        close: impl Fn(Instant) -> StepFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            name,
            progress: Mutex::new(Progress::Idle),
            close: Arc::new(close),
        }
    }

    pub(super) async fn close_startup(&self, deadline: Instant) -> Result<(), StepError> {
        let mut close = pin!(async { (self.close)(deadline).await });
        poll_fn(|cx| {
            catch_unwind(AssertUnwindSafe(|| close.as_mut().poll(cx)))
                .unwrap_or_else(|panic| Poll::Ready(Err(close_panic(panic))))
        })
        .await
    }

    async fn run(&self, stage: Stage, deadline: Instant) -> Result<(), StepError> {
        let mut progress = timeout_at(deadline, self.progress.lock())
            .await
            .map_err(|_| "deadline exceeded")?;
        let resumed = matches!(*progress, Progress::Running { .. });
        let result = self.advance(&mut progress, stage, deadline).await;
        if !resumed {
            return result;
        }
        let recheck = match &result {
            Ok(()) => matches!(*progress, Progress::Idle) && !matches!(stage, Stage::Signal),
            Err(error) => timed_out(error),
        };
        if recheck {
            if Instant::now() >= deadline {
                return result.and(Err("deadline exceeded".into()));
            }
            return self.advance(&mut progress, stage, deadline).await;
        }
        result
    }

    async fn advance(
        &self,
        progress: &mut Progress,
        stage: Stage,
        deadline: Instant,
    ) -> Result<(), StepError> {
        if matches!(progress, Progress::Idle) {
            if matches!(stage, Stage::Resources) && Instant::now() >= deadline {
                return Err("deadline exceeded".into());
            }
            let close = Arc::clone(&self.close);
            let grace = match stage {
                Stage::Ingress(until) => until,
                _ => deadline,
            };
            *progress = Progress::Running {
                task: tokio::spawn(async move { close(grace).await }),
                provisional: matches!(stage, Stage::Signal),
            };
        }
        if self.join(progress, deadline).await?
            && (!matches!(stage, Stage::Quiesce) || Instant::now() < deadline)
        {
            Ok(())
        } else {
            Err("deadline exceeded".into())
        }
    }

    async fn join(&self, progress: &mut Progress, deadline: Instant) -> Result<bool, StepError> {
        let Progress::Running { task, provisional } = progress else {
            return Ok(matches!(progress, Progress::Done));
        };
        let Ok(result) = timeout_at(deadline, task).await else {
            return Ok(false);
        };
        let provisional = *provisional;
        *progress = Progress::Idle;
        let result = match result {
            Ok(outcome) => outcome,
            Err(error) => Err(join_error(error)),
        };
        if let Err(error) = &result {
            tracing::error!(
                step = self.name,
                error = &**error as &(dyn std::error::Error + 'static),
                "close step failed"
            );
        } else if !provisional {
            *progress = Progress::Done;
        }
        result.map(|()| true)
    }
}

pub(super) fn join_error(error: tokio::task::JoinError) -> StepError {
    match error.try_into_panic() {
        Ok(payload) => close_panic(payload),
        Err(canceled) => canceled.into(),
    }
}

fn close_panic(payload: Box<dyn std::any::Any + Send>) -> StepError {
    format!(
        "close task panicked: {}",
        chatbot_platform::background::panic_message(payload)
    )
    .into()
}

fn timed_out(error: &StepError) -> bool {
    error.is::<tokio::time::error::Elapsed>()
        || matches!(
            error.downcast_ref::<chatbot_inbox::CloseError>(),
            Some(chatbot_inbox::CloseError::Deadline { .. })
        )
        || error.is::<chatbot_session::CloseError>()
        || matches!(
            error.downcast_ref::<super::listener::ShutdownError>(),
            Some(super::listener::ShutdownError::Deadline)
        )
        || error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|cause| cause.kind() == std::io::ErrorKind::TimedOut)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Budgets {
    pub http: Duration,
    pub workers: Duration,
}

pub(super) struct Plan {
    pub ingress: Vec<Step>,
    pub admission: Vec<Step>,
    pub profile: Vec<Arc<BackgroundLoop>>,
    pub loops: Vec<Arc<BackgroundLoop>>,
    pub quiesce: Option<Step>,
    pub inbox: Option<chatbot_inbox::Inbox>,
    pub workers: Vec<Step>,
    pub outputs: Vec<Step>,
    pub resources: Vec<Step>,
    pub budgets: Budgets,
    pub runtime: CancellationToken,
}

#[derive(Debug)]
pub enum CloseFailure {
    Step {
        stage: &'static str,
        step: &'static str,
        error: StepError,
    },
    Loop(LoopTimeout),
}

impl fmt::Display for CloseFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Step { stage, step, error } => {
                write!(
                    formatter,
                    "{stage}: close {step}: {}",
                    Chain(error.as_ref())
                )
            }
            Self::Loop(timeout) => write!(formatter, "{timeout}"),
        }
    }
}

pub(super) type FormatCause = fn(&dyn fmt::Display, &mut fmt::Formatter<'_>) -> fmt::Result;

#[derive(Debug)]
pub struct CloseError {
    failures: Vec<CloseFailure>,
}

impl CloseError {
    pub fn failures(&self) -> &[CloseFailure] {
        &self.failures
    }

    pub(super) fn fmt_causes(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        cause: FormatCause,
    ) -> fmt::Result {
        formatter.write_str("close app: ")?;
        for (index, failure) in self.failures.iter().enumerate() {
            if index > 0 {
                formatter.write_str("; ")?;
            }
            cause(failure, formatter)?;
        }
        Ok(())
    }
}

impl fmt::Display for CloseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_causes(formatter, |cause, f| cause.fmt(f))
    }
}

impl std::error::Error for CloseError {}

impl Plan {
    pub(super) async fn close(&self, deadline: Instant) -> Result<(), CloseError> {
        let workers = self.budgets.workers;
        let mut failures = Vec::new();
        let stopped = self.stop_ingress(&mut failures, deadline).await;
        let loops_stopped = self
            .stop_maintenance(&mut failures, budget(deadline, workers))
            .await;
        let drain_deadline = budget(deadline, workers);
        if !stage(
            &mut failures,
            Stage::Quiesce,
            self.quiesce.as_slice(),
            drain_deadline,
        )
        .await
        {
            if let Some(inbox) = &self.inbox
                && let Err(error) = inbox.release_buffered(budget(deadline, workers)).await
            {
                failures.push(CloseFailure::Step {
                    stage: Stage::Workers.label(),
                    step: "buffered webhook claims",
                    error: error.into(),
                });
            }
        } else if self.drain(&mut failures, stopped, drain_deadline).await {
            self.close_resources(&mut failures, loops_stopped, deadline)
                .await;
        }
        self.runtime.cancel();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(CloseError { failures })
        }
    }

    async fn drain(
        &self,
        failures: &mut Vec<CloseFailure>,
        ingress_stopped: bool,
        deadline: Instant,
    ) -> bool {
        if !stage(failures, Stage::Workers, &self.workers, deadline).await {
            return false;
        }
        if !ingress_stopped && !self.ingress_ended(failures, deadline).await {
            return false;
        }
        stage(failures, Stage::Finalize, &self.outputs, deadline).await
    }

    async fn stop_ingress(&self, failures: &mut Vec<CloseFailure>, deadline: Instant) -> bool {
        let Budgets { http, workers } = self.budgets;
        let grace = budget(deadline, http);
        let until = grace.checked_add(workers).unwrap_or(deadline).min(deadline);
        let ingress = stage(failures, Stage::Ingress(grace), &self.ingress, until).await;
        let admission = budget(until, workers);
        let admission_stopped = stage(failures, Stage::Admission, &self.admission, admission).await;
        ingress && admission_stopped
    }

    async fn ingress_ended(&self, failures: &mut Vec<CloseFailure>, deadline: Instant) -> bool {
        let mut ended = true;
        let ingress = self
            .ingress
            .iter()
            .map(|step| (Stage::Ingress(deadline), step));
        let admission = self.admission.iter().map(|step| (Stage::Admission, step));
        for (stage, step) in ingress.chain(admission) {
            let Ok(mut progress) = timeout_at(deadline, step.progress.lock()).await else {
                ended = false;
                continue;
            };
            match step.join(&mut progress, deadline).await {
                Ok(done) => ended &= done,
                Err(error) => {
                    ended = false;
                    failures.push(CloseFailure::Step {
                        stage: stage.label(),
                        step: step.name,
                        error,
                    });
                }
            }
        }
        ended
    }

    async fn stop_maintenance(&self, failures: &mut Vec<CloseFailure>, deadline: Instant) -> bool {
        for background in self.profile.iter().chain(&self.loops) {
            background.cancel();
        }
        let before = failures.len();
        failures.extend(stop_loops(&self.profile, deadline).await);
        failures.extend(stop_loops(&self.loops, deadline).await);
        failures.len() == before
    }

    async fn close_resources(
        &self,
        failures: &mut Vec<CloseFailure>,
        loops_stopped: bool,
        deadline: Instant,
    ) {
        let loop_budget = budget(deadline, self.budgets.workers);
        if !loops_stopped
            && (!loops_ended(&self.profile, loop_budget).await
                || !loops_ended(&self.loops, loop_budget).await)
        {
            return;
        }
        stage(failures, Stage::Resources, &self.resources, deadline).await;
    }
}

pub(super) fn budget(deadline: Instant, timeout: Duration) -> Instant {
    if timeout.is_zero() {
        deadline
    } else {
        deadline.min(Instant::now() + timeout)
    }
}

async fn stage(
    failures: &mut Vec<CloseFailure>,
    stage: Stage,
    steps: &[Step],
    deadline: Instant,
) -> bool {
    let mut complete = true;
    for step in steps {
        let role = if matches!(stage, Stage::Workers) && !complete {
            Stage::Signal
        } else {
            stage
        };
        if let Err(error) = step.run(role, deadline).await {
            complete &= matches!(stage, Stage::Workers)
                && matches!(
                    error.downcast_ref::<chatbot_inbox::CloseError>(),
                    Some(chatbot_inbox::CloseError::Settlement)
                );
            failures.push(CloseFailure::Step {
                stage: stage.label(),
                step: step.name,
                error,
            });
            if matches!(stage, Stage::Finalize) {
                break;
            }
        }
    }
    complete
}

async fn loops_ended(loops: &[Arc<BackgroundLoop>], deadline: Instant) -> bool {
    for background in loops {
        if !background.ended(deadline).await {
            return false;
        }
    }
    true
}

async fn stop_loops(loops: &[Arc<BackgroundLoop>], deadline: Instant) -> Vec<CloseFailure> {
    let mut failures = Vec::new();
    for background in loops {
        if let Err(error) = background.stop(deadline).await {
            failures.push(CloseFailure::Loop(error));
        }
    }
    failures
}
