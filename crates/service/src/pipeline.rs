use chatbot_commands::answer::{self, Question, Staging};
use chatbot_emoticon::parse::Command;
use chatbot_features::types::{IncomingMessage, LockScope, MessageContext};
use chatbot_inbox::{Job, Outcome, Processing};
use chatbot_observability::Event;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::{Content, StoredReply};
use iris_client::webhook::MESSAGE_TYPE_PHOTO;

use super::userlock::user_lock_key;

use super::assembly::Service;
use super::commands::longtext::{CommandShape, LongText, Restored};
use super::dispatch::Dispatch;
use super::images::{Attachment, Seen, Verdict, image_command, log_grounding, parse_off_runtime};
use super::observation::AttachedImages;
use super::ports::Ports;
use super::referenced::{Reference, ReferencedReply};
use super::routing::{Feed, Routed, observe_feed, route_job};
use super::scope::Attribution;

fn restore_failure(error: &chatbot_commands::sessioncmd::Error) -> Outcome {
    tracing::warn!(
        error = error as &(dyn std::error::Error + 'static),
        "restore_reply_target_failed"
    );
    match error {
        chatbot_commands::sessioncmd::Error::ScopeMismatch => Outcome::Unknown,
        _ => Outcome::Failed,
    }
}

struct Incoming<'a> {
    message: &'a IncomingMessage,
    command: Option<Command<'a>>,
    question: String,
    reference: Option<ReferencedReply>,
    images: AttachedImages,
    grounded: bool,
}

impl Incoming<'_> {
    fn question_kind(&self) -> Option<chatbot_emoticon::parse::CommandKind> {
        self.command
            .as_ref()
            .map(Command::kind)
            .filter(|kind| kind.is_question())
    }

    fn asks_question(&self) -> bool {
        self.question_kind().is_some() && !self.question.trim().is_empty()
    }

    fn thread_reference(&self) -> Option<(bool, bool)> {
        let reference = self.reference.as_ref()?;
        match reference.reference {
            Reference::Thread { matches } => Some((matches, !reference.source_text.is_empty())),
            Reference::Explicit => None,
        }
    }
}

fn command_shape(command: Option<&Command<'_>>) -> CommandShape {
    let kind = command.map(Command::kind);
    CommandShape {
        question: kind.is_some_and(chatbot_emoticon::parse::CommandKind::is_question),
        thread_preference: kind.is_some_and(loads_thread_preference),
    }
}

const fn loads_thread_preference(kind: chatbot_emoticon::parse::CommandKind) -> bool {
    use chatbot_emoticon::parse::CommandKind;
    !matches!(
        kind,
        CommandKind::AskUsage
            | CommandKind::AskUsageText
            | CommandKind::ThreadRepliesOn
            | CommandKind::ThreadRepliesOff
            | CommandKind::Emoticon
    )
}

fn log_incoming(incoming: &Incoming<'_>, meta: &MessageContext) {
    let kind = incoming.command.as_ref().map(Command::kind);
    let asked = matches!(kind, Some(chatbot_emoticon::parse::CommandKind::Ask));
    let question_length = asked.then(|| incoming.question.trim().chars().count());
    let plain_photo = kind.is_none() && incoming.message.message_type.trim() == MESSAGE_TYPE_PHOTO;
    macro_rules! received {
        ($level:ident) => {
            tracing::$level!(
                room = %meta.room_id,
                thread_id = %meta.thread_id,
                session_thread_id = %meta.session_thread_key().unwrap_or_default(),
                thread_scope = meta.thread_scope,
                user_id = %log_ref(&meta.user_id),
                command_accepted = kind.is_some(),
                command_kind = kind.map_or("", |kind| kind.into_str()),
                question_received = asked,
                incoming_length = incoming.message.text.trim().chars().count(),
                question_length,
                "bot_message_received"
            )
        };
    }
    if plain_photo {
        received!(debug);
    } else {
        received!(info);
    }
}

impl<P: Ports> chatbot_inbox::Dispatcher for Service<P> {
    async fn dispatch(&self, job: Job) {
        let processing = job.processing.clone();
        Attribution::Message(processing.clone())
            .scope(self.route(&processing, &job))
            .await;
    }
}

impl<P: Ports> Service<P> {
    async fn route(&self, processing: &Processing, job: &Job) {
        let metrics = self.handle.replies.metrics();
        if observe_feed(metrics, &job.message) != Feed::NotFeed {
            return;
        }
        let (message, primary) = match route_job(metrics, job) {
            Routed::Rejected(outcome) => return processing.report(outcome),
            Routed::Observer(message) => (message, false),
            Routed::Primary(message) => (message, true),
        };
        if !self.mention_returned(&message).await {
            return;
        }
        if primary {
            self.handle_incoming(processing, message).await;
        } else {
            self.observe_observer(&message).await;
        }
    }

    async fn mention_returned(&self, message: &IncomingMessage) -> bool {
        let Some(mentions) = &self.controllers.mentions else {
            return true;
        };
        let meta = MessageContext::from_incoming(message);
        match mentions.handle_return(message, Some(&meta)).await {
            chatbot_mentioninbox::delivery::Disposition::Continue => true,
            chatbot_mentioninbox::delivery::Disposition::RetryLater => {
                Attribution::report(Outcome::Failed);
                false
            }
        }
    }

    pub async fn handle_incoming(&self, processing: &Processing, mut message: IncomingMessage) {
        if message.text.trim().is_empty() && message.room_id.trim().is_empty() {
            return;
        }
        let mut meta = MessageContext::from_incoming(&message);
        meta.inbox_claim = processing.claim();
        let shape = command_shape(Command::parse(&message.text).as_ref());
        let long_text = LongText {
            replies: &self.handle.replies,
            resolver: &self.controllers.long_text,
            ledger: &self.handle.usage,
            preferences: &self.handle.preferences,
        };
        match long_text.restore(&message, &mut meta, shape).await {
            Restored::Unchanged => {}
            Restored::Text(text) => message.text = text,
            Restored::Failed(outcome) => return Attribution::report(outcome),
        }
        self.handle_command(processing, &message, meta).await;
    }

    async fn handle_command(
        &self,
        processing: &Processing,
        message: &IncomingMessage,
        mut meta: MessageContext,
    ) {
        let command = Command::parse(&message.text);
        meta.question_progress_eligible = matches!(command, Some(Command::Ask(_)));
        let own = command
            .as_ref()
            .and_then(Command::prompt)
            .unwrap_or_default();
        let Ok(Attachment { reference, images }) =
            parse_off_runtime(message, Attachment::parse).await
        else {
            tracing::warn!(room = %meta.room_id, "attachment_parse_offload_canceled");
            Attribution::report(Outcome::Failed);
            return;
        };
        let mut incoming = Incoming {
            message,
            question: own.to_owned(),
            reference,
            images,
            grounded: false,
            command,
        };
        if incoming.question_kind().is_some()
            && let Some(quoted) = incoming
                .reference
                .as_ref()
                .and_then(|reference| reference.quoted_prompt(own))
        {
            incoming.question = quoted;
            if incoming.thread_reference().is_some() {
                meta.thread_quote_prompt = true;
                meta.own_question_prompt = MessageContext::trimmed_non_empty(own);
            }
        }
        if self.screened(&incoming, &meta).await {
            return;
        }
        self.prepared(processing, incoming, meta).await;
    }

    async fn screened(&self, incoming: &Incoming<'_>, meta: &MessageContext) -> bool {
        let message = incoming.message;
        if self
            .controllers
            .identities
            .handle_event(&message.message_type, &message.text, meta)
            .await
        {
            return true;
        }
        if incoming.command.is_none() {
            return false;
        }
        if self.handle.escalation.reject_if_muted(meta).await {
            return true;
        }
        if !self
            .handle
            .access
            .reject_if_banned(self.handle.replies.metrics(), meta)
        {
            return false;
        }
        self.remember_attached(meta, &incoming.images).await.ok();
        log_incoming(incoming, meta);
        true
    }

    async fn prepared(
        &self,
        processing: &Processing,
        mut incoming: Incoming<'_>,
        mut meta: MessageContext,
    ) {
        let shape = command_shape(incoming.command.as_ref());
        self.handle
            .preferences
            .load(&mut meta, shape.thread_preference, shape.question)
            .await;
        if incoming.asks_question() && self.resumed_reply(&incoming, &meta).await {
            log_incoming(&incoming, &meta);
            return;
        }
        if let Verdict::Stop { log } = self.claimed_images(processing, &mut incoming, &meta).await {
            if log {
                log_incoming(&incoming, &meta);
            }
            return;
        }
        log_incoming(&incoming, &meta);
        self.accepted(processing, incoming, meta).await;
    }

    async fn accepted(
        &self,
        processing: &Processing,
        incoming: Incoming<'_>,
        mut meta: MessageContext,
    ) {
        if incoming.command.is_none() {
            self.handle.replies.metrics().count(Event::BotIgnored);
            return;
        }
        if self.observed_image(processing, &incoming, &meta).await
            || self.unavailable_thread_reference(&incoming, &meta).await
        {
            return;
        }
        let Incoming {
            command: Some(command),
            question,
            ..
        } = incoming
        else {
            return;
        };
        let dispatch = Dispatch {
            processing,
            meta: &mut meta,
            question: &question,
        };
        self.dispatch(dispatch, command).await;
    }

    async fn claimed_images(
        &self,
        processing: &Processing,
        incoming: &mut Incoming<'_>,
        meta: &MessageContext,
    ) -> Verdict {
        let command = incoming
            .command
            .as_ref()
            .map(|command| image_command(command, &incoming.question));
        let seen = Seen {
            processing,
            message: incoming.message,
            meta,
            command: command.as_ref(),
        };
        let attached = self.attached_images(seen, &incoming.images).await;
        if attached != Verdict::Continue {
            return attached;
        }
        let referenced = self
            .referenced_images(seen, incoming.reference.as_ref())
            .await;
        incoming.grounded = referenced.grounded;
        referenced.verdict
    }

    async fn observed_image(
        &self,
        processing: &Processing,
        incoming: &Incoming<'_>,
        meta: &MessageContext,
    ) -> bool {
        let command = incoming
            .command
            .as_ref()
            .map(|command| image_command(command, &incoming.question));
        let seen = Seen {
            processing,
            message: incoming.message,
            meta,
            command: command.as_ref(),
        };
        self.observed_images(seen, incoming.reference.as_ref())
            .await
    }

    async fn resumed_reply(&self, incoming: &Incoming<'_>, meta: &MessageContext) -> bool {
        let Some(kind) = incoming.question_kind() else {
            return false;
        };
        let Some(key) = user_lock_key(meta, LockScope::Ask) else {
            return false;
        };
        match self.handle.questions.has_reply(meta).await {
            Ok(false) => return false,
            Ok(true) => {}
            Err(error) => {
                self.handle.replies.question_error(meta, &error).await;
                return true;
            }
        }
        let Ok(Some(_lock)) = self.handle.locker.acquire(&key, std::time::Duration::ZERO) else {
            Attribution::report(Outcome::Failed);
            return true;
        };
        let stored = match self.handle.questions.load_reply(meta).await {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                Attribution::report(Outcome::Unknown);
                return true;
            }
            Err(error) => {
                self.handle.replies.question_error(meta, &error).await;
                return true;
            }
        };
        let restored = match self.reply_context(meta, &stored).await {
            Ok(restored) => restored,
            Err(outcome) => {
                Attribution::report(outcome);
                return true;
            }
        };
        let question = Question {
            context: &restored,
            prompt: &incoming.question,
            kind,
        };
        self.controllers
            .generation
            .answer
            .resume(question, &stored)
            .await;
        true
    }

    async fn reply_context(
        &self,
        meta: &MessageContext,
        stored: &StoredReply,
    ) -> Result<MessageContext, Outcome> {
        let reply = &stored.reply;
        if reply.room_id != meta.room_id
            || reply.user_id != meta.user_id
            || reply.canonical_message_id != meta.canonical_message_id
        {
            return Err(Outcome::Unknown);
        }
        let mut restored = meta.clone();
        if !stored.state.is_terminal()
            && let Some(answer) = reply.content.answer()
        {
            if answer.session_thread_id != meta.session_thread_key().unwrap_or_default() {
                return Err(Outcome::Unknown);
            }
            self.handle
                .sessions
                .restore_reply_session(&mut restored, &answer.active_session_id)
                .await
                .map_err(|error| restore_failure(&error))?;
        }
        restored.thread_replies = Some(!reply.thread_id.is_empty());
        restored.thread_id.clone_from(&reply.thread_id);
        restored.thread_scope = reply.thread_scope;
        Ok(restored)
    }

    async fn unavailable_thread_reference(
        &self,
        incoming: &Incoming<'_>,
        meta: &MessageContext,
    ) -> bool {
        let (Some((matches, text_present)), Some(kind)) =
            (incoming.thread_reference(), incoming.question_kind())
        else {
            return false;
        };
        if incoming.question.trim().is_empty() {
            return false;
        }
        if matches && text_present {
            if let Some(reference) = incoming.reference.as_ref().filter(|_| !incoming.grounded) {
                log_grounding(reference);
            }
            return false;
        }
        if meta.user_id.trim().is_empty() || self.handle.escalation.reject_if_muted(meta).await {
            return true;
        }
        let session_linked = match self.handle.sessions.thread_session_linked(meta).await {
            Ok(linked) => linked,
            Err(error) => {
                self.handle.session_resolved(meta, Err(error)).await;
                return true;
            }
        };
        self.handle.replies.metrics().count(if session_linked {
            Event::ThreadReferenceSessionFallback
        } else {
            Event::ThreadReferenceRefused
        });
        tracing::warn!(
            source_matches_thread = matches,
            text_present,
            session_linked,
            "thread_reference_unavailable"
        );
        if session_linked {
            return false;
        }
        self.thread_reference_notice(
            meta,
            Question {
                context: meta,
                prompt: &incoming.question,
                kind,
            },
        )
        .await;
        true
    }

    async fn thread_reference_notice(&self, meta: &MessageContext, question: Question<'_>) {
        let handle = &self.handle;
        if !matches!(handle.questions.load_reply(meta).await, Ok(None)) {
            return Attribution::report(Outcome::Failed);
        }
        let staging = Staging {
            reply_text: handle.replies.messages().get_in(
                &meta.room_id,
                "bot.errors.thread_reference_unavailable",
                &[],
            ),
            content: Content::Notice,
        };
        match answer::Runtime::stage_reply(handle, meta, staging).await {
            Ok(stored) => {
                self.controllers
                    .generation
                    .answer
                    .resume(question, &stored)
                    .await;
            }
            Err(error) => handle.replies.question_error(meta, &error).await,
        }
    }
}
