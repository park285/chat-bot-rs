use std::sync::Arc;

use chatbot_commands::adminchat;
use chatbot_commands::answer;
use chatbot_commands::chatstats::{self, Summarizer};
use chatbot_commands::image::{self, observed};
use chatbot_commands::question::{Pruner, Retention, StopError};
use chatbot_emoticon::{Emoticons, Warmup};
use chatbot_features::irisreply::Sender;
use chatbot_features::questionhelp::Card;
use chatbot_media::longtext::Resolver;
use chatbot_media::memberidentity;
use chatbot_media::profile::{self, IrisLookup, NicknameProjection, Roster};
use chatbot_mentioninbox::delivery;
use chatbot_mentioninbox::{AccessPolicy, StateRepository};
use tokio::time::Instant;

use super::core::{AnswerController, Handle, StartError, Wiring};
use super::lane::CloseError;
use super::options::{Attached, Options};
use super::ports::Ports;
use super::reply::Replies;

pub type Lookup<P> = IrisLookup<<P as Ports>::Iris>;
pub type Chats<P> = chatstats::Controller<Handle<P>, <P as Ports>::Iris, Lookup<P>>;
pub type Mentions<P> = delivery::Controller<StateRepository, Sender<<P as Ports>::Iris>, Lookup<P>>;
pub type Draws<P> = chatbot_draw::Controller<Handle<P>>;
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

pub struct MentionInbox {
    pub store: StateRepository,
    pub access: AccessPolicy,
}

pub struct Parts<P: Ports> {
    pub answer: answer::Parts<chatbot_session::Store>,
    pub draw: Option<chatbot_draw::Parts>,
    pub observed: Arc<observed::StateStore>,
    pub summarizer: Summarizer,
    pub roster: Arc<Roster>,
    pub admin_chat: Option<adminchat::Chat>,
    pub mentions: Option<MentionInbox>,
    pub retention: Arc<Retention>,
    pub extras: Extras<P>,
}

impl<P: Ports> Parts<P> {
    fn attached(&self) -> Attached {
        Attached {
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

impl<P: Ports> Service<P> {
    pub fn start(wiring: Wiring<P>, parts: Parts<P>, options: Options) -> Result<Self, StartError> {
        let lanes = options
            .validate(parts.attached())
            .map_err(StartError::Options)?;
        let iris = wiring.iris.clone();
        let projection = wiring.projection.clone();
        let messages = Arc::clone(&wiring.messages);
        let metrics = Arc::clone(&wiring.metrics);
        let guard = wiring.guard.clone();
        let handle = Handle::start(wiring, options, lanes)?;
        let Parts {
            answer,
            draw,
            observed,
            summarizer,
            roster,
            admin_chat,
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
        let image = image::Parts {
            observed,
            assembler: Arc::clone(&handle.assembler),
            guard,
            messages: Arc::clone(&messages),
            metrics: Arc::clone(&metrics),
        };
        let lookup = || IrisLookup::with_projection(iris.clone(), projection.clone());
        let controllers = Controllers {
            image: image_controller(&handle, image, Arc::clone(&generation))?,
            generation,
            chats: Arc::new(chatstats::Controller::new(
                handle.clone(),
                chatstats::Sources {
                    analytics: iris.clone(),
                    history: Some(lookup()),
                },
                Arc::clone(&messages),
                summarizer,
            )),
            profiles: profile::Controller::new(
                handle.clone(),
                Some(lookup()),
                Arc::clone(&roster),
                Arc::clone(&messages),
            ),
            admin: adminchat::Controller::new(admin_chat, Arc::clone(&messages), handle.clone()),
            identities: memberidentity::Controller::new(memberidentity::Deps {
                replier: handle.clone(),
                catalog: messages,
                roster,
                projection: Some(projection.clone()),
                banned_user_ids: handle.access.banned_users().clone(),
            }),
            mentions: mentions.map(|inbox| {
                delivery::Controller::new(delivery::Deps {
                    store: inbox.store,
                    sender: Sender::new(iris.clone()),
                    lookup: Some(lookup()),
                    metrics,
                    access: inbox.access,
                    banned_user_ids: handle.access.banned_users().clone(),
                    banned_room_ids: handle.access.banned_rooms().clone(),
                })
            }),
            long_text: Resolver::new(iris).map_err(StartError::LongText)?,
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

fn draw_controller<P: Ports>(handle: &Handle<P>, parts: Option<chatbot_draw::Parts>) -> Drawn<P> {
    let Some(parts) = parts.filter(|_| handle.options.draw.enabled) else {
        return Ok(None);
    };
    let settings = handle.options.draw_settings(&handle.access);
    let controller = chatbot_draw::Controller::new(parts, settings, handle.clone())
        .map(Arc::new)
        .map_err(StartError::Draw)?;
    Ok(Some(controller))
}

fn image_controller<P: Ports>(
    handle: &Handle<P>,
    parts: image::Parts<P::Iris>,
    generation: Arc<Generation<P>>,
) -> Result<Arc<Images<P>>, StartError> {
    let settings = image::Settings {
        job_timeout: handle.options.command.image_timeout,
        max_queue_age: handle.options.command.max_queue_age,
        lock_timeout: handle.options.image_lock_timeout(),
    };
    image::Controller::new(parts, settings, handle.clone(), generation)
        .map(Arc::new)
        .map_err(StartError::Image)
}
