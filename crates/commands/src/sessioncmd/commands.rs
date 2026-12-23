use std::sync::Arc;
use std::time::Duration;

use chatbot_features::types::{LockScope, MessageContext, ReplyPolicy};
use chatbot_platform::digest::log_ref;
use chatbot_session::{SessionError, SessionId, SessionMetadata, ThreadBinding};
use sqlitedb::WriteOptions;

use super::planning::Change;
use super::transaction::{self, NewSession};
use super::{COMMAND_LOCK_TIMEOUT, Controller, Error, MAX_COUNT_KEY, Runtime, owner, with_session};

pub(super) const UNAVAILABLE: &str = "bot.session.errors.unavailable";
pub(super) const UNAVAILABLE_LOG: &str = "send_session_unavailable_message_failed";
pub(super) const INVALID_NUMBER: &str = "bot.session.errors.invalid_number";
pub(super) const NOT_FOUND: &str = "bot.session.errors.not_found";
const LOAD_FAILED: &str = "bot.session.errors.load_failed";
const LOAD_FAILED_LOG: &str = "send_session_load_failed_message_failed";

pub(super) fn parse_seq(prompt: &str) -> Option<i64> {
    prompt.trim().parse::<i64>().ok().filter(|seq| *seq > 0)
}

const fn lookup_reply(error: SessionError) -> (&'static str, &'static str) {
    match error {
        SessionError::MetadataNotFound => (NOT_FOUND, "send_session_not_found_message_failed"),
        _ => (UNAVAILABLE, UNAVAILABLE_LOG),
    }
}

enum Activation {
    Done,
    Busy,
    Failed,
}

impl<R: Runtime> Controller<R> {
    pub(super) async fn session_lock(&self, context: &MessageContext) -> Option<R::Guard> {
        self.runtime
            .acquire_lock(context, LockScope::Session, Duration::ZERO)
            .await
    }

    async fn metadata_by_seq(&self, context: &MessageContext, seq: i64) -> Option<SessionMetadata> {
        match self.stores.metadata.get_by_seq(owner(context), seq).await {
            Ok(metadata) => Some(metadata),
            Err(error) => {
                tracing::warn!(room = %context.room_id, seq, error = &error as &(dyn std::error::Error + 'static), "session_lookup_failed");
                let (key, failure_log) = lookup_reply(error);
                self.reply_key(context, key, failure_log).await;
                None
            }
        }
    }

    pub async fn load(&self, context: &mut MessageContext, prompt: &str) {
        let Some(seq) = parse_seq(prompt) else {
            let failure_log = "send_session_invalid_number_message_failed";
            return self.reply_key(context, INVALID_NUMBER, failure_log).await;
        };
        let Some(_session) = self.session_lock(context).await else {
            return;
        };
        let Some(metadata) = self.metadata_by_seq(context, seq).await else {
            return;
        };
        match self.activate(context, &metadata).await {
            Activation::Busy => {}
            Activation::Failed => {
                self.reply_key(context, LOAD_FAILED, LOAD_FAILED_LOG).await;
            }
            Activation::Done => {
                context.active_session_id = metadata.session_id;
                context.session_origin_thread_id =
                    MessageContext::trimmed_non_empty(&metadata.thread_id);
                let message = self.messages.get_in(
                    &context.room_id,
                    "bot.session.load_done",
                    &[("Seq", &seq)],
                );
                self.reply(context, &message, "send_session_load_done_message_failed")
                    .await;
            }
        }
    }

    async fn activate(&self, context: &MessageContext, metadata: &SessionMetadata) -> Activation {
        let session_id = &metadata.session_id;
        if let Some(draw) = self
            .pending
            .get(owner(context), chatbot_session::planning::Work::Draw)
            && !draw.scope.is_empty()
            && draw.scope == context.thread_id.trim()
            && draw.id != *session_id
        {
            return Activation::Failed;
        }
        if let Err(error) = self
            .stores
            .replies
            .check_session_reply_allowed(session_id)
            .await
        {
            tracing::warn!(%session_id, error = &error as &(dyn std::error::Error + 'static), "session_load_guard_rejected");
            return Activation::Failed;
        }
        let target = with_session(context, session_id);
        let ask = self
            .runtime
            .acquire_lock(&target, LockScope::Ask, COMMAND_LOCK_TIMEOUT);
        let Some(_ask) = ask.await else {
            return Activation::Busy;
        };
        let binding = ThreadBinding {
            room_id: context.room_id.clone(),
            user_id: context.user_id.clone(),
            thread_id: context.thread_id.clone(),
            session_id: session_id.clone(),
        };
        match self.change_session(binding, Change::Load).await {
            Ok(()) => Activation::Done,
            Err(error) => {
                tracing::warn!(%session_id, error = &error as &(dyn std::error::Error + 'static), "session_load_set_active_failed");
                Activation::Failed
            }
        }
    }

    pub async fn pin(&self, context: &MessageContext, prompt: &str) {
        let Some(seq) = parse_seq(prompt) else {
            let failure_log = "send_session_pin_invalid_number_message_failed";
            return self.reply_key(context, INVALID_NUMBER, failure_log).await;
        };
        let Some(_session) = self.session_lock(context).await else {
            return;
        };
        let Some(metadata) = self.metadata_by_seq(context, seq).await else {
            return;
        };
        if !metadata.pinned && !self.pin_allowed(context).await {
            return;
        }
        self.persist_pin(context, &metadata.session_id, seq).await;
    }

    async fn persist_pin(&self, context: &MessageContext, session_id: &str, seq: i64) {
        let binding = ThreadBinding {
            room_id: context.room_id.clone(),
            user_id: context.user_id.clone(),
            thread_id: String::new(),
            session_id: session_id.to_owned(),
        };
        if let Err(error) = self.change_session(binding, Change::Pin).await {
            tracing::warn!(%session_id, error = &error as &(dyn std::error::Error + 'static), "session_pin_failed");
            let failure_log = "send_session_pin_error_message_failed";
            return self.reply_key(context, UNAVAILABLE, failure_log).await;
        }
        let message =
            self.messages
                .get_in(&context.room_id, "bot.session.pin_done", &[("Seq", &seq)]);
        self.reply(context, &message, "send_session_pin_done_message_failed")
            .await;
    }

    async fn pin_allowed(&self, context: &MessageContext) -> bool {
        let max = self.limits.max_pinned;
        match self.stores.metadata.count_pinned(owner(context)).await {
            Ok(count) if usize::try_from(count).is_ok_and(|count| count < max) => true,
            Ok(_) => {
                let message = self.messages.get_in(
                    &context.room_id,
                    "bot.session.errors.pinned_limit",
                    &[("Max", &max)],
                );
                let failure_log = "send_session_pinned_limit_message_failed";
                self.reply(context, &message, failure_log).await;
                false
            }
            Err(error) => {
                tracing::warn!(room = %context.room_id, error = &error as &(dyn std::error::Error + 'static), "session_count_pinned_failed");
                let failure_log = "send_session_count_pinned_error_message_failed";
                self.reply_key(context, UNAVAILABLE, failure_log).await;
                false
            }
        }
    }

    pub async fn unpin(&self, context: &MessageContext, prompt: &str) {
        let Some(seq) = parse_seq(prompt) else {
            let failure_log = "send_session_unpin_invalid_number_message_failed";
            return self.reply_key(context, INVALID_NUMBER, failure_log).await;
        };
        let Some(_session) = self.session_lock(context).await else {
            return;
        };
        let Some(metadata) = self.metadata_by_seq(context, seq).await else {
            return;
        };
        let session_id = &metadata.session_id;
        if let Err(error) = self.stores.catalog.unpin_session(session_id, None).await {
            tracing::warn!(%session_id, error = &error as &(dyn std::error::Error + 'static), "session_unpin_failed");
            let failure_log = "send_session_unpin_error_message_failed";
            return self.reply_key(context, UNAVAILABLE, failure_log).await;
        }
        let message =
            self.messages
                .get_in(&context.room_id, "bot.session.unpin_done", &[("Seq", &seq)]);
        self.reply(context, &message, "send_session_unpin_done_message_failed")
            .await;
    }

    pub async fn create(&self, context: &mut MessageContext) {
        let Some(_session) = self.session_lock(context).await else {
            return;
        };
        let Some(_work) = self.work_locks(context).await else {
            return;
        };
        let thread_id = context.thread_id.trim().to_owned();
        match self.create_session(context, thread_id).await {
            Ok(seq) => {
                let message = self.messages.get_in(
                    &context.room_id,
                    "bot.session.new_done",
                    &[("Seq", &seq)],
                );
                let policy = ReplyPolicy {
                    effect_committed: true,
                    ..ReplyPolicy::new("send_session_new_done_message_failed")
                };
                self.runtime
                    .send_reply_with_policy(context, &message, policy)
                    .await;
            }
            Err(error) => self.reply_create_failure(context, &error).await,
        }
    }

    async fn work_locks(&self, context: &MessageContext) -> Option<[R::Guard; 3]> {
        let ask = self
            .runtime
            .acquire_lock(context, LockScope::Ask, COMMAND_LOCK_TIMEOUT)
            .await?;
        let draw = self
            .runtime
            .acquire_lock(context, LockScope::Draw, COMMAND_LOCK_TIMEOUT)
            .await?;
        let image = self
            .runtime
            .acquire_lock(context, LockScope::Image, COMMAND_LOCK_TIMEOUT)
            .await?;
        Some([ask, draw, image])
    }

    async fn reply_create_failure(&self, context: &MessageContext, error: &Error) {
        if let Error::MaxCount(max) = error {
            tracing::warn!(room = %context.room_id, max, "session_new_max_count_reached");
            let message = self
                .messages
                .get_in(&context.room_id, MAX_COUNT_KEY, &[("Max", max)]);
            let failure_log = "send_session_new_max_count_message_failed";
            return self.reply(context, &message, failure_log).await;
        }
        tracing::warn!(room = %context.room_id, error = error as &(dyn std::error::Error + 'static), "session_new_failed");
        let failure_log = "send_session_new_create_error_message_failed";
        self.reply_key(context, UNAVAILABLE, failure_log).await;
    }

    pub(super) async fn create_session(
        &self,
        context: &mut MessageContext,
        thread_id: String,
    ) -> Result<i64, Error> {
        let new = NewSession {
            room_id: context.room_id.clone(),
            user_id: context.user_id.clone(),
            thread_id,
            session_id: SessionId::generate()
                .map_err(Error::SessionId)?
                .into_inner(),
            max_count: self.limits.max_count,
        };
        let catalog = Arc::clone(&self.stores.catalog);
        let (created, new) = self
            .stores
            .db
            .write(WriteOptions::default(), move |tx| {
                let created = transaction::create(tx, &new, &[])?;
                catalog.publish_new(tx, new.owner(), &new.session_id)?;
                Ok((created, new))
            })
            .await
            .map_err(Error::from_write)?;
        if created.pruned > 0 {
            tracing::info!(
                room = %context.room_id,
                user_id = %log_ref(&context.user_id),
                pruned = created.pruned,
                max_count = self.limits.max_count,
                "session_auto_pruned"
            );
        }
        context.active_session_id = new.session_id;
        context.session_origin_thread_id = MessageContext::trimmed_non_empty(&new.thread_id);
        Ok(created.seq)
    }
}
