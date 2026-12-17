use std::collections::HashSet;
use std::sync::Arc;

use chatbot_commands::adminchat;
use chatbot_commands::answer;
use chatbot_commands::chatstats::{self, Summarizer};
use chatbot_commands::image::{self, observed};
use chatbot_commands::question::{Pruner, Retention, StopError};
use chatbot_features::draw;
use chatbot_features::emoticon::{Emoticons, Warmup};
use chatbot_features::irisreply::Sender;
use chatbot_features::longtext::Resolver;
use chatbot_features::memberidentity;
use chatbot_features::mentioninbox::delivery;
use chatbot_features::mentioninbox::{AccessPolicy, StateRepository};
use chatbot_features::profile::{self, IrisLookup, NicknameProjection, Roster};
use chatbot_features::questionhelp::Card;
use chatbot_platform::observability::Metrics;
use chatbot_platform::promptguard::BlockingGuard;
use chatbot_state::messages::Catalog;
use tokio::time::Instant;

use super::core::{AnswerController, Handle, StartError, Wiring};
use super::lane::CloseError;
use super::options::{Attached, Exempt, Options};
use super::ports::Ports;
use super::reply::Replies;

pub type Lookup<P> = IrisLookup<<P as Ports>::Iris>;
pub type Chats<P> = chatstats::Controller<Handle<P>, <P as Ports>::Iris, Lookup<P>>;
pub type Mentions<P> = delivery::Controller<StateRepository, Sender<<P as Ports>::Iris>, Lookup<P>>;
pub type Draws<P> = draw::Controller<Handle<P>>;
pub type Images<P> = image::Controller<Handle<P>, <P as Ports>::Iris>;
type Drawn<P> = Result<Option<Arc<Draws<P>>>, StartError>;
pub type Profiles<P> = profile::Controller<Handle<P>, Lookup<P>>;
pub type Identities<P> = memberidentity::Controller<Handle<P>, NicknameProjection>;

pub struct Help<G> {
    pub cards: Vec<Card>,
    pub gate: G,
}

pub struct Extras<P: Ports> {
    pub hangang: Option<P::Hangang>,
    pub emoticons: Arc<Emoticons>,
    pub stock: Option<P::Stock>,
    pub help: Option<Help<P::Cards>>,
    pub help_text: String,
}

pub struct Drawing {
    pub parts: draw::Parts,
    pub exempt: Exempt,
}

pub struct MentionInbox {
    pub store: StateRepository,
    pub access: AccessPolicy,
}

#[derive(Clone, Debug, Default)]
pub struct Banned {
    pub users: HashSet<String>,
    pub rooms: HashSet<String>,
}

pub struct Parts<P: Ports> {
    pub answer: answer::Parts<chatbot_state::session::Store>,
    pub draw: Option<Drawing>,
    pub observed: Arc<observed::StateStore>,
    pub summarizer: Summarizer,
    pub roster: Arc<Roster>,
    pub admin_chat: Option<adminchat::Chat>,
    pub banned: Banned,
    pub mentions: Option<MentionInbox>,
    pub retention: Arc<Retention>,
    pub extras: Extras<P>,
}

impl<P: Ports> Parts<P> {
    fn attached(&self) -> Attached {
        Attached {
            mention_repository: self.mentions.is_some(),
            grounder: self.answer.grounder.is_some(),
            draw: self.draw.is_some(),
        }
    }
}

pub struct Generation<P: Ports> {
    pub answer: AnswerController<P>,
    pub draw: Option<Arc<Draws<P>>>,
    pub(super) replies: Arc<Replies<P::Iris>>,
}

pub struct Controllers<P: Ports> {
    pub generation: Arc<Generation<P>>,
    pub image: Arc<Images<P>>,
    pub chats: Arc<Chats<P>>,
    pub profiles: Profiles<P>,
    pub admin: adminchat::Controller<Handle<P>>,
    pub identities: Identities<P>,
    pub mentions: Option<Mentions<P>>,
    pub long_text: Resolver<P::Iris>,
}

pub struct Wired<P: Ports> {
    pub handle: Handle<P>,
    pub controllers: Controllers<P>,
    pub extras: Extras<P>,
    pruner: Pruner,
    warmup: Warmup,
}

pub struct Service<P: Ports>(Arc<Wired<P>>);

impl<P: Ports> Clone for Service<P> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<P: Ports> std::ops::Deref for Service<P> {
    type Target = Wired<P>;

    fn deref(&self) -> &Wired<P> {
        &self.0
    }
}

struct Shared<P: Ports> {
    iris: P::Iris,
    projection: NicknameProjection,
    messages: Arc<Catalog>,
    metrics: Arc<Metrics>,
    guard: BlockingGuard,
}

impl<P: Ports> Shared<P> {
    fn from_wiring(wiring: &Wiring<P>) -> Self {
        Self {
            iris: wiring.iris.clone(),
            projection: wiring.projection.clone(),
            messages: Arc::clone(&wiring.messages),
            metrics: Arc::clone(&wiring.metrics),
            guard: wiring.guard.clone(),
        }
    }

    fn lookup(&self) -> Lookup<P> {
        IrisLookup::with_projection(self.iris.clone(), self.projection.clone())
    }
}

impl<P: Ports> Service<P> {
    pub fn start(wiring: Wiring<P>, parts: Parts<P>, options: Options) -> Result<Self, StartError> {
        let lanes = options
            .validate(parts.attached())
            .map_err(StartError::Options)?;
        let shared = Shared::from_wiring(&wiring);
        let handle = Handle::start(wiring, options, lanes)?;
        let Parts {
            answer,
            draw,
            observed,
            summarizer,
            roster,
            admin_chat,
            banned,
            mentions,
            retention,
            extras,
        } = parts;
        let generation = Arc::new(Generation {
            answer: answer::Controller::new(answer, handle.options.answer.clone(), handle.clone())
                .map_err(StartError::Answer)?,
            draw: draw_controller(&handle, draw)?,
            replies: Arc::clone(&handle.replies),
        });
        let controllers = Controllers {
            image: image_controller(&handle, &shared, observed, Arc::clone(&generation))?,
            generation,
            chats: Arc::new(chats(&handle, &shared, summarizer)),
            profiles: profiles(&handle, &shared, Arc::clone(&roster)),
            admin: adminchat::Controller::new(
                admin_chat,
                Arc::clone(&shared.messages),
                handle.clone(),
            ),
            identities: identities(&handle, &shared, roster, &banned),
            mentions: mentions
                .filter(|_| handle.options.mention_inbox)
                .map(|inbox| mention_delivery(&shared, inbox, banned)),
            long_text: Resolver::new(shared.iris.clone()).map_err(StartError::LongText)?,
        };
        let warmup = extras.emoticons.start_warmup();
        Ok(Self(Arc::new(Wired {
            handle,
            controllers,
            extras,
            pruner: Pruner::start(retention),
            warmup,
        })))
    }

    pub fn worker_snapshots(
        &self,
    ) -> std::collections::BTreeMap<&'static str, super::core::LaneSnapshot> {
        self.handle.pools.snapshots()
    }

    pub fn quiesce(&self) {
        self.handle.pools.quiesce();
    }

    pub async fn close(&self, deadline: Instant) -> Vec<CloseError> {
        let (warmed, pruned, mut failures) = tokio::join!(
            self.warmup.stop(deadline),
            self.pruner.stop(deadline),
            self.handle.close(deadline),
        );
        if !warmed {
            failures.push(CloseError {
                lane: "emoticon warmup",
            });
        }
        match pruned {
            Ok(()) => {}
            Err(StopError::Expired) => failures.push(CloseError {
                lane: "question usage pruner",
            }),
            Err(StopError::Failed(error)) => {
                tracing::error!(%error, "question_usage_pruner_failed");
            }
        }
        failures
    }
}

fn draw_controller<P: Ports>(handle: &Handle<P>, drawing: Option<Drawing>) -> Drawn<P> {
    let Some(drawing) = drawing.filter(|_| handle.options.draw.enabled) else {
        return Ok(None);
    };
    let settings = handle.options.draw_settings(drawing.exempt);
    let controller = draw::Controller::new(drawing.parts, settings, handle.clone())
        .map(Arc::new)
        .map_err(StartError::Draw)?;
    Ok(Some(controller))
}

fn image_controller<P: Ports>(
    handle: &Handle<P>,
    shared: &Shared<P>,
    observed: Arc<observed::StateStore>,
    generation: Arc<Generation<P>>,
) -> Result<Arc<Images<P>>, StartError> {
    let parts = image::Parts {
        observed,
        assembler: Arc::clone(&handle.assembler),
        guard: shared.guard.clone(),
        messages: Arc::clone(&shared.messages),
        metrics: Arc::clone(&shared.metrics),
    };
    let settings = image::Settings {
        job_timeout: handle.options.command.image_timeout,
        max_queue_age: handle.options.command.max_queue_age,
        lock_timeout: handle.options.image_lock_timeout(),
    };
    image::Controller::new(parts, settings, handle.clone(), generation)
        .map(Arc::new)
        .map_err(StartError::Image)
}

fn profiles<P: Ports>(handle: &Handle<P>, shared: &Shared<P>, roster: Arc<Roster>) -> Profiles<P> {
    profile::Controller::new(
        handle.clone(),
        Some(shared.lookup()),
        roster,
        Arc::clone(&shared.messages),
    )
}

fn chats<P: Ports>(handle: &Handle<P>, shared: &Shared<P>, summarizer: Summarizer) -> Chats<P> {
    let sources = chatstats::Sources {
        analytics: shared.iris.clone(),
        history: Some(shared.lookup()),
    };
    chatstats::Controller::new(
        handle.clone(),
        sources,
        Arc::clone(&shared.messages),
        summarizer,
    )
}

fn identities<P: Ports>(
    handle: &Handle<P>,
    shared: &Shared<P>,
    roster: Arc<Roster>,
    banned: &Banned,
) -> Identities<P> {
    memberidentity::Controller::new(memberidentity::Deps {
        replier: handle.clone(),
        catalog: Arc::clone(&shared.messages),
        roster,
        projection: Some(shared.projection.clone()),
        banned_user_ids: banned.users.clone(),
    })
}

fn mention_delivery<P: Ports>(
    shared: &Shared<P>,
    inbox: MentionInbox,
    banned: Banned,
) -> Mentions<P> {
    delivery::Controller::new(delivery::Deps {
        store: inbox.store,
        sender: Sender::new(shared.iris.clone()),
        lookup: Some(shared.lookup()),
        metrics: shared.metrics.clone(),
        access: inbox.access,
        banned_user_ids: banned.users,
        banned_room_ids: banned.rooms,
    })
}
