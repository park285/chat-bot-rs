use std::mem::DropGuard;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

use chatbot_guard::promptguard::{CheckError, Enforcement, Source};
use chatbot_inbox::{Outcome, Processing};
use chatbot_media::ImageSource;
use chatbot_media::profile::log_ref;
use chatbot_observability::Event;
use chatbot_quota::{DrawOperation, DrawOutcome, DrawRequest, DrawState, Enforcer};
use chatbot_session::prompt::ContextTitle;
use chatbot_session::{Session, recent_context_messages};
use thiserror::Error;
use tokio::time::{Instant, timeout};

use super::job::Admitted;
use super::request::{
    Base, CONTEXT_MESSAGES, Command, Lineage, REFRESH_AFTER_EDITS, Request, context_line,
    with_context,
};
use super::{Controller, DEPENDENCY_TIMEOUT, FAILED, Notice, REFRESH_KEY, Runtime};
use crate::state::{ImageState, StateError, check_image_size, has_reusable_scope};
use chatbot_features::types::{ImageDownloadResult, LockScope, MessageContext};

const CONTEXT_TITLE: ContextTitle = ContextTitle::new("draw session memory");
const QUEUE_FULL_KEY: &str = "bot.draw.queue_full";
const QUEUE_FULL_LOG: &str = "send_draw_queue_full_message_failed";
const DOWNLOAD_FAILED: Notice = Notice::new(
    "bot.image.download_failed",
    "send_draw_edit_image_download_failure_message_failed",
);
const QUOTA_UNAVAILABLE: Notice = Notice::new(
    "bot.draw.quota_unavailable",
    "send_draw_quota_unavailable_message_failed",
);

struct Snapshot {
    context: MessageContext,
    latest: String,
    state: Option<ImageState>,
}

type ReserveResult = Result<DrawOperation, chatbot_quota::Error>;

fn reserve_owned<G: Send + 'static>(
    processing: &Processing,
    quota: Arc<Enforcer>,
    request: DrawRequest,
    lock: G,
) -> impl Future<Output = Option<(G, ReserveResult)>> + Send + use<G> {
    let deadline = Some(Instant::now() + DEPENDENCY_TIMEOUT);
    let (deliver, receive) = oneshot::channel();
    let (finish, child) = oneshot::channel();
    processing.defer(child);
    tokio::spawn(async move {
        let reservation = quota.reserve_draw(request, deadline).await;
        let (cancel, aborted) = oneshot::channel();
        let handoff = DropGuard::new((lock, reservation), move |owned| {
            drop(cancel.send(owned));
        });
        drop(deliver.send(handoff));
        let outcome = match aborted.await {
            Ok((_guard, Ok(operation))) if operation.new => {
                release_unclaimed(&quota, &operation).await
            }
            Ok((_, Err(chatbot_quota::Error::CommitUnknown(_)))) => Outcome::Unknown,
            _ => Outcome::Success,
        };
        finish.send(outcome).ok();
    });
    async move { receive.await.ok().map(DropGuard::dismiss) }
}

async fn release_unclaimed(quota: &Enforcer, operation: &DrawOperation) -> Outcome {
    match quota
        .finish_draw(operation, DrawOutcome::Released, None)
        .await
    {
        Ok(()) => Outcome::Success,
        Err(error) => {
            tracing::error!(
                error = &error as &(dyn std::error::Error + 'static),
                "draw_reservation_release_failed"
            );
            Outcome::Unknown
        }
    }
}

impl<R: Runtime> Controller<R> {
    pub async fn handle(
        self: &Arc<Self>,
        processing: &Processing,
        context: &MessageContext,
        command: Command,
    ) {
        let Command { prompt, base } = command;
        let prompt = prompt.as_str();
        if !self.admit(context, prompt).await {
            return;
        }
        let Some(lock) = self
            .runtime
            .acquire_lock(context, LockScope::Draw, Duration::ZERO)
            .await
        else {
            return;
        };
        let Some((context, request)) = self.prepare(context, prompt, base).await else {
            return;
        };
        let Some((lock, operation)) = self.reserve(processing, &context, lock).await else {
            return;
        };
        let admitted = Admitted {
            prompt: prompt.trim().to_owned(),
            request,
            operation,
        };
        if !self
            .runtime
            .enqueue(processing, &context, self.job(admitted, lock))
            .await
        {
            self.runtime
                .notify_queue_full(&context, QUEUE_FULL_KEY, QUEUE_FULL_LOG)
                .await;
        }
    }

    async fn admit(&self, context: &MessageContext, prompt: &str) -> bool {
        if context.user_id.trim().is_empty() {
            self.parts.metrics.count(Event::BotIgnored);
            return false;
        }
        let checked = self
            .parts
            .guard
            .check(
                prompt.to_owned(),
                Source::ImagePrompt,
                Enforcement::Interactive,
            )
            .await;
        if let Err(error) = checked {
            self.runtime.guard_failure(context, &error).await;
            return false;
        }
        true
    }

    async fn prepare(
        &self,
        context: &MessageContext,
        prompt: &str,
        base: Base,
    ) -> Option<(MessageContext, Request)> {
        let Snapshot {
            context,
            latest,
            state,
        } = self.snapshot(context, prompt, &base).await?;
        let request = match (base, state) {
            (Base::Previous, None) => Request::Generate { prompt: latest },
            (Base::Previous | Base::Reference(_), Some(state)) => {
                self.continued(&context, latest, state).await?
            }
            (Base::Upload(source), _) | (Base::Reference(source), None) => {
                self.uploaded(&context, latest, &source).await?
            }
        };
        Some((context, request))
    }

    async fn snapshot(
        &self,
        context: &MessageContext,
        prompt: &str,
        base: &Base,
    ) -> Option<Snapshot> {
        let locks = self.snapshot_locks(context).await?;
        let context = self.runtime.resolve_session(context).await?;
        let (latest, state) = self.read_snapshot(&context, prompt, base).await?;
        drop(locks);
        Some(Snapshot {
            context,
            latest,
            state,
        })
    }

    async fn read_snapshot(
        &self,
        context: &MessageContext,
        prompt: &str,
        base: &Base,
    ) -> Option<(String, Option<ImageState>)> {
        let state = self.reused_state(context, base).await?;
        let session = self.session_context(context).await?;
        let latest = self
            .guarded_prompt(context, prompt, session.as_ref())
            .await?;
        Some((latest, state))
    }

    async fn reused_state(
        &self,
        context: &MessageContext,
        base: &Base,
    ) -> Option<Option<ImageState>> {
        if base.reuses_state() {
            self.previous_state(context).await
        } else {
            Some(None)
        }
    }

    async fn guarded_prompt(
        &self,
        context: &MessageContext,
        prompt: &str,
        session: Option<&Session>,
    ) -> Option<String> {
        match self.latest_prompt(prompt, session).await {
            Ok(latest) => Some(latest),
            Err(error) => {
                self.runtime.guard_failure(context, &error).await;
                None
            }
        }
    }

    async fn session_context(&self, context: &MessageContext) -> Option<Option<Session>> {
        match self.runtime.session(&context.active_session_id).await {
            Ok(session) => Some(session),
            Err(error) => {
                self.generation_failed(context, &error).await;
                None
            }
        }
    }

    async fn snapshot_locks(&self, context: &MessageContext) -> Option<(R::Guard, R::Guard)> {
        let settings = &self.settings;
        let ask = self
            .runtime
            .acquire_lock(context, LockScope::Ask, settings.ask_lock_timeout)
            .await?;
        let image = self
            .runtime
            .acquire_lock(context, LockScope::Image, settings.image_lock_timeout)
            .await?;
        Some((image, ask))
    }

    async fn previous_state(&self, context: &MessageContext) -> Option<Option<ImageState>> {
        if !has_reusable_scope(context) {
            return Some(None);
        }
        match timeout(DEPENDENCY_TIMEOUT, self.parts.states.get(context)).await {
            Ok(Ok(state)) => Some(state),
            Ok(Err(StateError::NoValidCandidate(count))) => {
                tracing::warn!(count, "draw_state_candidates_rejected");
                Some(None)
            }
            Ok(Err(error)) => {
                self.generation_failed(context, &error).await;
                None
            }
            Err(elapsed) => {
                self.generation_failed(context, &elapsed).await;
                None
            }
        }
    }

    async fn latest_prompt(
        &self,
        prompt: &str,
        session: Option<&Session>,
    ) -> Result<String, CheckError> {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Ok(String::new());
        }
        let Some(session) = session else {
            return Ok(prompt.to_owned());
        };
        let mut messages = recent_context_messages(session, CONTEXT_TITLE, CONTEXT_MESSAGES);
        messages.retain(|message| !message.content.trim().is_empty());
        if messages.is_empty() {
            return Ok(with_context(&[], prompt));
        }
        let fields = messages
            .iter()
            .map(|message| message.content.clone())
            .collect::<Vec<String>>();
        let blocked = self
            .parts
            .guard
            .blocked_fields(fields, Source::SessionContext, Enforcement::Persistent)
            .await?;
        let mut lines = Vec::new();
        let mut excluded = 0_usize;
        for (message, blocked) in messages.iter().zip(blocked) {
            if blocked {
                excluded += 1;
            } else {
                lines.push(context_line(message));
            }
        }
        if excluded > 0 {
            tracing::warn!(excluded, "draw_session_context_excluded");
        }
        Ok(with_context(&lines, prompt))
    }

    async fn continued(
        &self,
        context: &MessageContext,
        latest: String,
        state: ImageState,
    ) -> Option<Request> {
        if state.edit_count < REFRESH_AFTER_EDITS {
            let lineage = Lineage::Continued {
                prompt: state.prompt,
                edit_count: state.edit_count,
            };
            return Some(Request::Edit {
                prompt: latest,
                base: state.image,
                lineage,
            });
        }
        let values = [("previous", state.prompt.trim()), ("latest", latest.trim())];
        match self.parts.prompts.render(REFRESH_KEY, &values) {
            Ok(rendered) => Some(Request::Edit {
                prompt: rendered.trim().to_owned(),
                base: state.image,
                lineage: Lineage::Refreshed {
                    prompt: state.prompt,
                },
            }),
            Err(error) => {
                self.generation_failed(context, &error).await;
                None
            }
        }
    }

    async fn uploaded(
        &self,
        context: &MessageContext,
        latest: String,
        source: &ImageSource,
    ) -> Option<Request> {
        let image: Result<ImageDownloadResult, ImageLoadError<R::LoadError>> =
            match self.runtime.load_image(context, source).await {
                Ok(image) => checked_input(image),
                Err(error) => Err(ImageLoadError::Load(error)),
            };
        match image {
            Ok(base) => Some(Request::Edit {
                prompt: latest,
                base,
                lineage: Lineage::Fresh,
            }),
            Err(error) => {
                tracing::warn!(
                    user_id = %log_ref(&context.user_id),
                    error = &error as &(dyn std::error::Error + 'static),
                    "draw_image_load_failed"
                );
                self.say(context, DOWNLOAD_FAILED).await;
                None
            }
        }
    }

    async fn reserve(
        &self,
        processing: &Processing,
        context: &MessageContext,
        lock: R::Guard,
    ) -> Option<(R::Guard, DrawOperation)> {
        let settings = &self.settings;
        let exempt = settings.exempt_rooms.contains(context.room_id.trim())
            || settings.exempt_users.contains(context.user_id.trim());
        let request = DrawRequest::new(context, exempt, settings.quota_lease);
        let (lock, result) =
            reserve_owned(processing, Arc::clone(&self.parts.quota), request, lock).await?;
        match result {
            Ok(operation) if operation.new => return Some((lock, operation)),
            Ok(DrawOperation {
                state: DrawState::Reserved | DrawState::ProviderStarted | DrawState::Unknown,
                ..
            })
            | Err(chatbot_quota::Error::ClaimLost) => processing.report(Outcome::Unknown),
            Ok(_) => {}
            Err(error) => {
                if matches!(error, chatbot_quota::Error::CommitUnknown(_)) {
                    processing.report(Outcome::Unknown);
                }
                self.quota_failed(context, &error).await;
            }
        }
        None
    }

    async fn quota_failed(&self, context: &MessageContext, error: &chatbot_quota::Error) {
        match error {
            chatbot_quota::Error::Exceeded { used, limit } => {
                let message = self.parts.messages.get_in(
                    &context.room_id,
                    "bot.draw.quota_exceeded",
                    &[("Used", used), ("Limit", limit)],
                );
                let policy = Notice::new("", "send_draw_quota_exceeded_message_failed").policy();
                self.runtime
                    .send_reply_with_policy(context, &message, policy)
                    .await;
            }
            chatbot_quota::Error::CommitUnknown(_) => {
                tracing::warn!(
                    error = error as &(dyn std::error::Error + 'static),
                    "draw_quota_commit_unknown"
                );
                self.say(context, super::settle::OUTCOME_UNKNOWN).await;
            }
            chatbot_quota::Error::Unavailable
            | chatbot_quota::Error::Store(_)
            | chatbot_quota::Error::Expired => {
                tracing::warn!(
                    error = error as &(dyn std::error::Error + 'static),
                    "draw_quota_unavailable"
                );
                self.say(context, QUOTA_UNAVAILABLE).await;
            }
            error => self.generation_failed(context, error).await,
        }
    }

    pub(super) async fn generation_failed(
        &self,
        context: &MessageContext,
        error: &(dyn std::error::Error + Sync + 'static),
    ) {
        self.parts.metrics.count(Event::BotGenerationFailure);
        tracing::error!(error = error as &(dyn std::error::Error + 'static), room = %context.room_id, "draw_generation_failed");
        self.say(context, FAILED).await;
    }
}

#[derive(Debug, Error)]
enum ImageLoadError<E> {
    #[error("image is empty")]
    Empty,
    #[error(transparent)]
    Size(#[from] StateError),
    #[error(transparent)]
    Load(E),
}

fn checked_input<E>(image: ImageDownloadResult) -> Result<ImageDownloadResult, ImageLoadError<E>> {
    if image.data.is_empty() {
        return Err(ImageLoadError::Empty);
    }
    check_image_size(image.data.len())?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::reserve_owned;
    use crate::controller::tests::{Harness, context};
    use chatbot_inbox::{Outcome, Processing};
    use chatbot_quota::DrawRequest;
    use std::sync::Arc;
    use std::time::Duration;

    async fn wait_for_charge(harness: &Harness) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while harness.used().await == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "reservation not committed"
            );
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn dropping_the_reservation_receiver_refunds_only_its_own_charge() {
        let harness = Harness::new(vec![]).await;
        let request = DrawRequest::new(&context(), false, Duration::from_secs(300));
        let processing = Processing::default();
        let handoff = reserve_owned(&processing, Arc::clone(&harness.quota), request.clone(), ());
        wait_for_charge(&harness).await;
        drop(handoff);
        assert_eq!(processing.settled().await, Outcome::Success);
        assert_eq!(harness.used().await, 0);
        harness
            .quota
            .reserve_draw(request.clone(), None)
            .await
            .expect("newer reservation");
        let duplicate = Processing::default();
        drop(reserve_owned(
            &duplicate,
            Arc::clone(&harness.quota),
            request,
            (),
        ));
        assert_eq!(duplicate.settled().await, Outcome::Success);
        assert_eq!(harness.used().await, 1);
        assert_eq!(harness.server.seen(), 0);
        harness.close().await;
    }
}
