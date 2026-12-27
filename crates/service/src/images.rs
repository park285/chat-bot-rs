use chatbot_commands::image::observed::ObservedError;
use chatbot_commands::image::{self, Origin, url_sources};
use chatbot_emoticon::parse::{Command, CommandKind};
use chatbot_features::types::{IncomingMessage, MessageContext};
use chatbot_inbox::{Outcome, Processing};
use chatbot_media::ImageSource;
use chatbot_platform::offload::{Canceled, Offload};

use super::assembly::Service;
use super::observation::{AttachedImages, store_outcome};
use super::ports::Ports;
use super::referenced::{Reference, ReferencedReply, SourceType};
use super::scope::Attribution;

static ATTACHMENT_PARSES: Offload = Offload::new(4 << 10, 2);

pub async fn parse_off_runtime<T: Send + 'static>(
    message: &IncomingMessage,
    parse: fn(&IncomingMessage) -> T,
) -> Result<T, Canceled> {
    if ATTACHMENT_PARSES.fits_inline(message.attachment.len()) {
        return Ok(parse(message));
    }
    let owned = message.clone();
    ATTACHMENT_PARSES.try_run(move || parse(&owned)).await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub reference: Option<ReferencedReply>,
    pub images: AttachedImages,
}

impl Attachment {
    pub fn parse(message: &IncomingMessage) -> Self {
        Self {
            reference: ReferencedReply::parse(message),
            images: AttachedImages::parse(message),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Continue,
    Stop { log: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt<'a> {
    pub origin: Origin<'a>,
    pub log_handled: bool,
    pub declined: Verdict,
}

impl<'a> Attempt<'a> {
    const fn claim(origin: Origin<'a>) -> Self {
        Self {
            origin,
            log_handled: true,
            declined: Verdict::Continue,
        }
    }
}

pub fn attached_attempt(images: &AttachedImages) -> Option<Attempt<'_>> {
    let (sources, log): (&[ImageSource], bool) = match images {
        AttachedImages::Undeclared => return None,
        AttachedImages::Invalid(_) | AttachedImages::Unusable => (&[], false),
        AttachedImages::Usable(sources) => (sources, true),
    };
    Some(Attempt {
        origin: Origin::Attached(sources),
        log_handled: true,
        declined: Verdict::Stop { log },
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Linked {
    Absent,
    Valid(Vec<ImageSource>),
    Invalid,
}

impl Linked {
    pub fn of(reference: &ReferencedReply) -> Self {
        if reference.image_urls.is_empty() {
            return Self::Absent;
        }
        url_sources(&reference.image_urls).map_or(Self::Invalid, Self::Valid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedPlan<'a> {
    pub ground: bool,
    pub attempts: Vec<Attempt<'a>>,
}

const INVALID_LINKS: Origin<'static> = Origin::Unavailable {
    message_type: "",
    attachment_present: true,
};

pub fn referenced_plan<'a>(
    reference: &'a ReferencedReply,
    message: &'a IncomingMessage,
    kind: Option<CommandKind>,
    linked: &'a Linked,
) -> ReferencedPlan<'a> {
    let thread = matches!(reference.reference, Reference::Thread { .. });
    let unavailable = Origin::Unavailable {
        message_type: &message.message_type,
        attachment_present: !message.attachment.trim().is_empty(),
    };
    if thread
        && kind.is_some_and(CommandKind::is_question)
        && !matches_thread_source_image(reference, &message.thread_id)
    {
        let attempts: Vec<Attempt<'_>> = reference
            .media_declared
            .then_some(Attempt {
                origin: unavailable,
                log_handled: false,
                declined: Verdict::Continue,
            })
            .into_iter()
            .collect();
        return ReferencedPlan {
            ground: false,
            attempts,
        };
    }
    let sources = (!reference.image_sources.is_empty()).then_some(Origin::Referenced {
        sources: &reference.image_sources,
        thread,
    });
    let links = match linked {
        Linked::Absent => None,
        Linked::Valid(sources) => Some(Origin::Referenced { sources, thread }),
        Linked::Invalid => Some(INVALID_LINKS),
    };
    let explicit_draw =
        reference.reference == Reference::Explicit && kind == Some(CommandKind::DrawImage);
    let visual_missing = reference.visual_declared && reference.image_count() == 0;
    let missing = (visual_missing || explicit_draw).then_some(unavailable);
    ReferencedPlan {
        ground: true,
        attempts: [sources, links, missing]
            .into_iter()
            .flatten()
            .map(Attempt::claim)
            .collect(),
    }
}

pub fn matches_thread_source_image(reference: &ReferencedReply, thread_id: &str) -> bool {
    let thread_id = thread_id.trim();
    if thread_id.is_empty() || reference.source_log_id != thread_id {
        return false;
    }
    match reference.source_type {
        Some(SourceType::Photo | SourceType::File) => reference.image_count() == 1,
        Some(SourceType::MultiPhoto) => !reference.image_sources.is_empty(),
        _ => false,
    }
}

pub fn allows_observed(
    reference: Option<&ReferencedReply>,
    kind: CommandKind,
    attachment: &str,
) -> bool {
    match reference.map(|reference| reference.reference) {
        None | Some(Reference::Explicit) => true,
        Some(Reference::Thread { matches }) => {
            !kind.is_question()
                || attachment.trim().is_empty()
                || (matches && reference.is_some_and(|reference| !reference.source_text.is_empty()))
        }
    }
}

pub fn image_command<'a>(command: &Command<'a>, question: &'a str) -> Command<'a> {
    match command {
        Command::Ask(_) => Command::Ask(question),
        Command::AskImage(_) => Command::AskImage(question),
        other => other.clone(),
    }
}

pub fn log_grounding(reference: &ReferencedReply) {
    let kind = match reference.reference {
        Reference::Explicit => "explicit",
        Reference::Thread { .. } => "thread",
    };
    tracing::info!(
        reference_kind = kind,
        source_type = reference.source_type.map_or("", |source| source.code()),
        image_count = reference.image_count(),
        text_present = !reference.source_text.is_empty(),
        visual_declared = reference.visual_declared,
        truncated = reference.truncated,
        "referenced_context_grounding"
    );
}

#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    pub processing: &'a Processing,
    pub message: &'a IncomingMessage,
    pub meta: &'a MessageContext,
    pub command: Option<&'a Command<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Referenced {
    pub verdict: Verdict,
    pub grounded: bool,
}

impl<P: Ports> Service<P> {
    pub async fn remember_attached(
        &self,
        meta: &MessageContext,
        images: &AttachedImages,
    ) -> Result<(), ObservedError> {
        match images.observable_sources() {
            Some(sources) => self.controllers.image.remember(meta, sources).await,
            None => Ok(()),
        }
    }

    pub async fn observe_observer(&self, message: &IncomingMessage) {
        let Ok(images) = parse_off_runtime(message, AttachedImages::parse).await else {
            tracing::warn!("observer_attachment_parse_offload_canceled");
            Attribution::report(Outcome::Failed);
            return;
        };
        if let Some(outcome) = images.parse_outcome() {
            return Attribution::report(outcome);
        }
        let meta = MessageContext::from_incoming(message);
        if let Err(error) = self.remember_attached(&meta, &images).await {
            Attribution::report(store_outcome(&error));
        }
    }

    pub async fn attached_images(&self, seen: Seen<'_>, images: &AttachedImages) -> Verdict {
        let Some(attempt) = attached_attempt(images) else {
            return Verdict::Continue;
        };
        self.remember_attached(seen.meta, images).await.ok();
        self.attempt_images(seen, vec![attempt]).await
    }

    pub async fn referenced_images(
        &self,
        seen: Seen<'_>,
        reference: Option<&ReferencedReply>,
    ) -> Referenced {
        let Some(reference) = reference else {
            return Referenced {
                verdict: Verdict::Continue,
                grounded: false,
            };
        };
        let linked = Linked::of(reference);
        let kind = seen.command.map(Command::kind);
        let plan = referenced_plan(reference, seen.message, kind, &linked);
        if plan.ground {
            log_grounding(reference);
        }
        Referenced {
            verdict: self.attempt_images(seen, plan.attempts).await,
            grounded: plan.ground,
        }
    }

    pub async fn observed_images(
        &self,
        seen: Seen<'_>,
        reference: Option<&ReferencedReply>,
    ) -> bool {
        let Some(command) = seen.command else {
            return false;
        };
        if !allows_observed(reference, command.kind(), &seen.message.attachment) {
            return false;
        }
        let incoming = image::Incoming {
            processing: seen.processing,
            context: seen.meta,
            command,
        };
        self.controllers
            .image
            .handle(incoming, Origin::Observed)
            .await
    }

    async fn attempt_images(&self, seen: Seen<'_>, attempts: Vec<Attempt<'_>>) -> Verdict {
        for attempt in attempts {
            let handled = match seen.command {
                Some(command) => {
                    let incoming = image::Incoming {
                        processing: seen.processing,
                        context: seen.meta,
                        command,
                    };
                    self.controllers
                        .image
                        .handle(incoming, attempt.origin)
                        .await
                }
                None => false,
            };
            if handled {
                return Verdict::Stop {
                    log: attempt.log_handled,
                };
            }
            if attempt.declined != Verdict::Continue {
                return attempt.declined;
            }
        }
        Verdict::Continue
    }
}
