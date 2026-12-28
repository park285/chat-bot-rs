use std::sync::Arc;
use std::time::Duration;

use chatbot_commands::sessioncmd;
use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{LockScope, Locker, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_features::userlock::{
    InMemoryLocker, LockGuard, escape_lock_key_part, normalize_lock_key_part,
};
use chatbot_observability::Event;
use chatbot_platform::digest::log_ref;

use super::reply::Replies;

pub const USER_LOCK_SLACK: Duration = Duration::from_secs(15);

const ALREADY_PROCESSING_KEY: &str = "bot.errors.already_processing";
const GENERATION_FAILED_KEY: &str = "bot.errors.generation_failed";

pub fn owner_lock_key(room_id: &str, user_id: &str, scope: LockScope) -> Option<String> {
    let user_id = user_id.trim();
    if user_id.is_empty() {
        return None;
    }
    let user_id = escape_lock_key_part(user_id);
    let room_id = normalize_lock_key_part(room_id, "room-root");
    Some(format!("bot:lock:{scope}:{room_id}:{user_id}"))
}

pub fn user_lock_key(meta: &MessageContext, scope: LockScope) -> Option<String> {
    owner_lock_key(&meta.room_id, &meta.user_id, scope)
}

pub fn owner_has_active_lock(locker: &InMemoryLocker, room_id: &str, user_id: &str) -> bool {
    [
        LockScope::Session,
        LockScope::Ask,
        LockScope::Draw,
        LockScope::Image,
    ]
    .into_iter()
    .any(|scope| owner_lock_key(room_id, user_id, scope).is_some_and(|key| locker.is_locked(&key)))
}

const fn lease_ttl(scope: LockScope, ttl: Duration) -> Duration {
    match scope {
        LockScope::Session | LockScope::Draw => Duration::ZERO,
        LockScope::Ask | LockScope::Image | LockScope::Summary => ttl,
    }
}

pub struct UserLocks<T> {
    locker: InMemoryLocker,
    replies: Arc<Replies<T>>,
}

impl<T> UserLocks<T> {
    pub const fn new(locker: InMemoryLocker, replies: Arc<Replies<T>>) -> Self {
        Self { locker, replies }
    }
}

impl<T: ReplyTransport + Send + Sync> PolicyReplier for UserLocks<T> {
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

impl<T: ReplyTransport + Send + Sync> sessioncmd::Runtime for UserLocks<T> {}

impl<T: ReplyTransport + Send + Sync> Locker for UserLocks<T> {
    type Guard = LockGuard;

    async fn acquire_lock(
        &self,
        meta: &MessageContext,
        scope: LockScope,
        ttl: Duration,
    ) -> Option<LockGuard> {
        let replies = &self.replies;
        let acquired = user_lock_key(meta, scope)
            .ok_or(chatbot_features::userlock::LockError::KeyUnavailable)
            .and_then(|key| self.locker.acquire(&key, lease_ttl(scope, ttl)));
        match acquired {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                replies.metrics().count(Event::BotAlreadyProcessing);
                tracing::info!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    thread_id = %meta.thread_id,
                    session_thread_id = %meta.session_thread_key().unwrap_or_default(),
                    scope = scope.into_str(),
                    "bot_ask_rejected_already_processing"
                );
                replies
                    .send_message(
                        meta,
                        ALREADY_PROCESSING_KEY,
                        "send_already_processing_message_failed",
                    )
                    .await;
                None
            }
            Err(error) => {
                tracing::warn!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    thread_id = %meta.thread_id,
                    session_thread_id = %meta.session_thread_key().unwrap_or_default(),
                    scope = scope.into_str(),
                    error = &error as &(dyn std::error::Error + 'static),
                    "bot_user_lock_key_unavailable"
                );
                replies
                    .send_message(
                        meta,
                        GENERATION_FAILED_KEY,
                        "send_user_lock_failure_message_failed",
                    )
                    .await;
                None
            }
        }
    }
}
