mod answer;
mod image;
mod jobs;

use std::time::Duration;

use chatbot_admin::audit::{self, ListOptions, ListPage};
use chatbot_admin::{AuditTrail, SessionTargets, Target, TargetError};
use chatbot_commands::sessioncmd;
use chatbot_features::irisreply::DeliveryError;
use chatbot_features::profile::MediaDownloader;
use chatbot_features::types::{
    Handoff, ImageDownloadResult, ImageReplyCommand, LockScope, Locker, MessageContext,
    PolicyReplier, ReplyPolicy, ReplySender,
};
use chatbot_features::userlock::LockGuard;
use chatbot_platform::digest::log_ref;
use chatbot_platform::health::DependencySnapshot;
use chatbot_platform::health::StatusSource;
use chatbot_state::session::Session;

use super::core::Handle;
use super::mention::canonical_nickname;
use super::ports::Ports;

pub use answer::{ErrorReply, settle_detached};
pub use chatbot_features::usage::QuestionSettlement;
pub use jobs::{admit_reported, refusal_outcome};

const GENERATION_FAILED_KEY: &str = "bot.errors.generation_failed";

impl<P: Ports> PolicyReplier for Handle<P> {
    async fn send_reply_with_policy(
        &self,
        context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> bool {
        self.replies
            .send_reply_with_policy(context, message, policy)
            .await
    }
}

impl<P: Ports> Locker for Handle<P> {
    type Guard = LockGuard;

    async fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        ttl: Duration,
    ) -> Option<LockGuard> {
        self.basic.locks.acquire_lock(context, scope, ttl).await
    }
}

impl<P: Ports> ReplySender for Handle<P> {
    type Error = DeliveryError;

    async fn send_image_reply(&self, command: ImageReplyCommand) -> Result<(), DeliveryError> {
        let attempt = super::scope::ReplyAttempt::start();
        let result = self.replies.sender().send_image_reply(command).await;
        attempt.finish(result.as_ref().err().map_or(
            chatbot_state::inbox::Outcome::Success,
            super::reply::delivery_outcome,
        ));
        result
    }

    async fn send_guarded_image(
        &self,
        handoff: Handoff<'_, ImageReplyCommand>,
    ) -> Option<Result<(), DeliveryError>> {
        let attempt = super::scope::ReplyGuard::pending(handoff.guard);
        let result = self
            .replies
            .sender()
            .send_guarded_image(attempt.handoff(handoff.command))
            .await;
        attempt.finish(match &result {
            None => chatbot_state::inbox::Outcome::Failed,
            Some(Err(error)) => super::reply::delivery_outcome(error),
            Some(Ok(())) => chatbot_state::inbox::Outcome::Success,
        });
        result
    }
}

impl<P: Ports> chatbot_features::profile::Runtime for Handle<P> {
    async fn send_profile_image(
        &self,
        meta: &MessageContext,
        command: ImageReplyCommand,
    ) -> chatbot_state::inbox::Outcome {
        self.replies.send_command_image(meta, &command).await
    }
}

impl<P: Ports> MediaDownloader for Handle<P> {
    type Error = <chatbot_features::media::ImageDownloader as MediaDownloader>::Error;

    async fn download_profile_media(&self, url: &str) -> Result<ImageDownloadResult, Self::Error> {
        self.media.download_profile_media(url).await
    }
}

impl<P: Ports> StatusSource for Handle<P> {
    async fn dependency_status(&self) -> DependencySnapshot {
        self.status.dependency_status().await
    }
}

impl<P: Ports> AuditTrail for Handle<P> {
    async fn append_audit(&self, event: audit::Event) -> Result<(), audit::Error> {
        self.audit.append_audit(event).await
    }

    async fn list_audit(&self, options: ListOptions) -> Result<ListPage, audit::Error> {
        self.audit.list_audit(options).await
    }
}

fn target_context(target: &Target) -> MessageContext {
    MessageContext::with_scope(
        target.room_id.as_str(),
        target.thread_id_str(),
        target.user_id.as_str(),
    )
}

fn target_error(error: sessioncmd::Error) -> TargetError {
    match error {
        sessioncmd::Error::TargetBusy(_)
        | sessioncmd::Error::Session(chatbot_state::session::SessionError::RepliesPending) => {
            TargetError::Busy
        }
        sessioncmd::Error::Audit(error) => TargetError::Audit(Box::new(error)),
        other => TargetError::Failed(Box::new(other)),
    }
}

impl<P: Ports> SessionTargets for Handle<P> {
    async fn load_session_target(&self, target: &Target) -> Result<Option<Session>, TargetError> {
        let resolved = self
            .targets
            .snapshot_target(&target_context(target))
            .await
            .map_err(target_error)?;
        if resolved.active_session_id.is_empty() {
            return Ok(None);
        }
        self.memory
            .load(&resolved.active_session_id)
            .await
            .map(Some)
            .map_err(|error| TargetError::Failed(Box::new(error)))
    }

    async fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> Result<(), TargetError> {
        self.targets
            .reset_target(&target_context(target), Some((self.audit.clone(), event)))
            .await
            .map_err(target_error)
    }
}

impl<P: Ports> Handle<P> {
    pub async fn send_sender_mention(
        &self,
        context: &MessageContext,
        failure_log: &'static str,
    ) -> Option<chatbot_state::inbox::Outcome> {
        let nickname = canonical_nickname(&self.lookup, context).await;
        self.replies
            .send_mention(context, &nickname, failure_log)
            .await
    }

    pub async fn resolve_question_session(
        &self,
        context: &MessageContext,
    ) -> Option<MessageContext> {
        let _session = self
            .acquire_lock(context, LockScope::Session, Duration::ZERO)
            .await?;
        let mut resolved = context.clone();
        let outcome = self.sessions.resolve_question_session(&mut resolved).await;
        self.session_resolved(&resolved, outcome)
            .await
            .then_some(resolved)
    }

    pub async fn plan_draw(&self, context: &MessageContext) -> Option<MessageContext> {
        let _session = self
            .acquire_lock(context, LockScope::Session, Duration::ZERO)
            .await?;
        let mut resolved = context.clone();
        let outcome = self.sessions.plan_draw(&mut resolved).await;
        self.session_resolved(&resolved, outcome)
            .await
            .then_some(resolved)
    }

    pub async fn session_resolved(
        &self,
        context: &MessageContext,
        outcome: Result<(), sessioncmd::Error>,
    ) -> bool {
        let Err(error) = outcome else {
            return true;
        };
        tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %context.room_id, user_id = %log_ref(&context.user_id), "resolve_active_session_failed");
        if let sessioncmd::Error::MaxCount(max) = error {
            let message = self
                .replies
                .messages()
                .get(sessioncmd::MAX_COUNT_KEY, &[("Max", &max)]);
            let policy = ReplyPolicy::new("send_resolve_session_max_count_message_failed");
            self.replies
                .send_reply_with_policy(context, &message, policy)
                .await;
        } else {
            self.replies
                .send_message(
                    context,
                    GENERATION_FAILED_KEY,
                    "send_resolve_session_failure_message_failed",
                )
                .await;
        }
        false
    }

    pub async fn load_session(
        &self,
        session_id: &str,
    ) -> Result<Session, chatbot_state::session::StoreError> {
        self.memory.load(session_id).await
    }
}
