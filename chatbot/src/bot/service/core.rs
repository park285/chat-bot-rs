use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::task::TaskTracker;

use crate::admin::Probes;
use crate::admin::audit::AuditLog;
use crate::bot::abuse::StateTracker;
use crate::bot::answer::{self, SessionMemory};
use crate::bot::media::{Assembler, ImageDownloader};
use crate::bot::profile::{IrisLookup, NicknameProjection};
use crate::bot::question;
use crate::bot::quota::Enforcer;
use crate::bot::sessioncmd;
use crate::bot::usage;
use crate::bot::userlock::InMemoryLocker;
use crate::config::SUMMARY;
use crate::messages::Catalog;
use crate::platform::observability::Metrics;
use crate::platform::promptguard::BlockingGuard;
use crate::session;

use super::access::AccessLists;
use super::assembly::Draws;
use super::commands::preferences::Preferences;
use super::escalation::Escalation;
use super::lane::{CloseError, Lane};
use super::locks::{Basic, Locking, Quiet};
use super::options::{Lanes, Options};
use super::ports::Ports;
use super::queuefull::QueueFullNotices;
use super::reply::Replies;

const COMMAND: &str = "command";
const DRAW: &str = "draw";
const DRAW_KIND_PREFIX: &str = "draw.";

pub struct Stores {
    pub sessions: sessioncmd::Stores,
    pub memory: session::Store,
    pub questions: question::Replies,
    pub preferences: crate::storage::userprefs::Store,
    pub escalation: Option<StateTracker>,
    pub quota: Option<Arc<Enforcer>>,
    pub audit: AuditLog,
    pub status: Arc<Probes>,
}

pub struct Shared<P: Ports> {
    pub replies: Arc<Replies<P::Iris>>,
    pub locker: InMemoryLocker,
    pub basic: Basic<P::Iris>,
    pub paid: super::paidwork::Limiter,
    pub questions: question::Replies,
    pub usage: usage::Repository,
    pub escalation: Escalation<Option<StateTracker>>,
    pub access: AccessLists,
    pub preferences: Preferences,
    pub sessions: sessioncmd::Controller<Basic<P::Iris>>,
    pub targets: sessioncmd::Controller<Quiet<P::Iris>>,
    pub memory: session::Store,
    pub notices: QueueFullNotices<P::Windows>,
    pub quota: Option<Arc<Enforcer>>,
    pub media: ImageDownloader,
    pub status: Arc<Probes>,
    pub audit: AuditLog,
    pub options: Options,
    pub pools: Pools,
    pub settlements: TaskTracker,
    pub lookup: IrisLookup<P::Iris>,
    pub assembler: Arc<Assembler<P::Iris>>,
    pub answer: OnceLock<Weak<AnswerController<P>>>,
    pub draw: OnceLock<Weak<Draws<P>>>,
}

pub type AnswerController<P> = answer::Controller<Handle<P>, SessionMemory>;

pub struct Handle<P: Ports>(Arc<Shared<P>>);

impl<P: Ports> Clone for Handle<P> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<P: Ports> std::ops::Deref for Handle<P> {
    type Target = Shared<P>;

    fn deref(&self) -> &Shared<P> {
        &self.0
    }
}

pub struct Wiring<P: Ports> {
    pub iris: P::Iris,
    pub stores: Stores,
    pub access: AccessLists,
    pub windows: P::Windows,
    pub messages: Arc<Catalog>,
    pub metrics: Arc<Metrics>,
    pub guard: BlockingGuard,
    pub media: ImageDownloader,
    pub projection: NicknameProjection,
}

#[derive(Debug)]
pub enum StartError {
    Options(super::options::OptionsError),
    Answer(answer::SetupError),
    Draw(crate::bot::draw::SetupError),
    Image(crate::bot::image::SetupError),
    LongText(crate::bot::media::ClientError),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Options(error @ super::options::OptionsError::Lane(..)) => error.fmt(formatter),
            Self::Options(_) => formatter.write_str("validate service options"),
            Self::Answer(_) => formatter.write_str("create answer controller"),
            Self::Draw(_) => formatter.write_str("create draw controller"),
            Self::Image(_) => formatter.write_str("create image controller"),
            Self::LongText(_) => formatter.write_str("create long text resolver"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Options(error @ super::options::OptionsError::Lane(..)) => {
                std::error::Error::source(error)
            }
            Self::Options(error) => Some(error),
            Self::Answer(error) => Some(error),
            Self::Draw(error) => Some(error),
            Self::Image(error) => Some(error),
            Self::LongText(error) => Some(error),
        }
    }
}

impl<P: Ports> Handle<P> {
    pub fn start(wiring: Wiring<P>, options: Options, lanes: Lanes) -> Result<Self, StartError> {
        let Wiring {
            iris,
            stores,
            messages,
            metrics,
            ..
        } = wiring;
        let lookup = IrisLookup::with_projection(iris.clone(), wiring.projection);
        let assembler = Arc::new(Assembler::new(iris.clone()));
        let sender = crate::bot::irisreply::Sender::new(iris);
        let replies = Arc::new(Replies::new(
            sender,
            Arc::clone(&messages),
            Arc::clone(&metrics),
        ));
        let locking = Locking::new(Arc::clone(&replies));
        let usage = stores.sessions.replies.clone();
        let (sessions, targets) =
            session_controllers(stores.sessions, &messages, options.sessions, &locking);
        let pools = Pools::start(lanes, options.command.cleanup_timeout)?;
        Ok(Self(Arc::new(Shared {
            locker: locking.locker(),
            basic: locking.basic(),
            paid: super::paidwork::Limiter::default(),
            questions: stores.questions,
            usage,
            escalation: Escalation::new(stores.escalation, wiring.guard, Arc::clone(&metrics)),
            access: wiring.access,
            preferences: Preferences::new(stores.preferences, options.lookup_timeout),
            sessions,
            targets,
            memory: stores.memory,
            notices: QueueFullNotices::new(wiring.windows),
            quota: stores.quota,
            media: wiring.media,
            status: stores.status,
            audit: stores.audit,
            options,
            pools,
            settlements: TaskTracker::new(),
            lookup,
            assembler,
            answer: OnceLock::new(),
            draw: OnceLock::new(),
            replies,
        })))
    }

    pub async fn close(&self, deadline: Instant) -> Vec<CloseError> {
        let mut failures = self.pools.close(deadline).await;
        self.settlements.close();
        if tokio::time::timeout_at(deadline, self.settlements.wait())
            .await
            .is_err()
        {
            failures.push(CloseError {
                lane: "question settlement",
            });
        }
        failures
    }

    pub fn attach_answer(&self, controller: &Arc<AnswerController<P>>) {
        if self.answer.set(Arc::downgrade(controller)).is_err() {
            tracing::error!("answer_controller_already_attached");
        }
    }

    pub fn answer_controller(&self) -> Option<Arc<AnswerController<P>>> {
        self.answer.get().and_then(Weak::upgrade)
    }

    pub fn attach_draw(&self, controller: &Arc<Draws<P>>) {
        if self.draw.set(Arc::downgrade(controller)).is_err() {
            tracing::error!("draw_controller_already_attached");
        }
    }

    pub fn draw_controller(&self) -> Option<Arc<Draws<P>>> {
        self.draw.get().and_then(Weak::upgrade)
    }
}

type SessionControllers<T> = (
    sessioncmd::Controller<Basic<T>>,
    sessioncmd::Controller<Quiet<T>>,
);

fn session_controllers<T: super::ports::Iris>(
    stores: sessioncmd::Stores,
    messages: &Arc<Catalog>,
    limits: sessioncmd::Limits,
    locking: &Locking<T>,
) -> SessionControllers<T> {
    let basic = sessioncmd::Controller::new(
        clone_stores(&stores),
        Arc::clone(messages),
        limits,
        locking.basic(),
    );
    let quiet = sessioncmd::Controller::new(stores, Arc::clone(messages), limits, locking.quiet());
    (basic, quiet)
}

fn clone_stores(stores: &sessioncmd::Stores) -> sessioncmd::Stores {
    sessioncmd::Stores {
        db: Arc::clone(&stores.db),
        catalog: Arc::clone(&stores.catalog),
        metadata: Arc::clone(&stores.metadata),
        replies: stores.replies.clone(),
    }
}

pub struct Pools {
    command: Lane,
    summary: Lane,
    draw: Lane,
    draw_enabled: bool,
}

#[derive(Clone, Debug)]
pub struct LaneSnapshot {
    pub executor: workercontract::ExecutorSnapshot,
    pub queue: workercontract::QueueSnapshot,
    pub totals: workercontract::WorkerTotals,
}

impl Pools {
    fn start(lanes: Lanes, cleanup_timeout: Duration) -> Result<Self, StartError> {
        let start = |name: &'static str, settings| {
            Lane::start(name, settings).map_err(|error| {
                StartError::Options(super::options::OptionsError::Lane(name, error))
            })
        };
        Ok(Self {
            command: start(COMMAND, lanes.command)?,
            summary: start(SUMMARY, lanes.summary)?,
            draw_enabled: lanes.draw.is_some(),
            draw: match lanes.draw {
                Some(settings) => start(DRAW, settings)?,
                None => Lane::disabled(DRAW, cleanup_timeout),
            },
        })
    }

    pub fn for_kind(&self, kind: &str) -> &Lane {
        if kind == SUMMARY {
            &self.summary
        } else if kind.starts_with(DRAW_KIND_PREFIX) {
            &self.draw
        } else {
            &self.command
        }
    }

    pub fn active(&self) -> impl Iterator<Item = &Lane> {
        let draw = self.draw_enabled.then_some(&self.draw);
        [Some(&self.command), draw, Some(&self.summary)]
            .into_iter()
            .flatten()
    }

    pub fn snapshots(&self) -> std::collections::BTreeMap<&'static str, LaneSnapshot> {
        self.active()
            .map(|lane| {
                let snapshot = LaneSnapshot {
                    executor: lane.executor_snapshot(),
                    queue: lane.queue_snapshot(),
                    totals: lane.totals(),
                };
                (lane.name(), snapshot)
            })
            .collect()
    }

    pub fn quiesce(&self) {
        for lane in self.all() {
            lane.quiesce();
        }
    }

    const fn all(&self) -> [&Lane; 3] {
        [&self.command, &self.draw, &self.summary]
    }

    async fn close(&self, deadline: Instant) -> Vec<CloseError> {
        for lane in self.all() {
            lane.shut();
        }
        let mut failures = Vec::new();
        for lane in self.all() {
            if lane.drained(deadline).await.is_err() {
                failures.push(CloseError {
                    lane: close_label(lane.name()),
                });
            }
        }
        failures
    }
}

fn close_label(lane: &'static str) -> &'static str {
    if lane == SUMMARY {
        "chat summary"
    } else {
        lane
    }
}
