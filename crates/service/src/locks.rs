use std::sync::Arc;
use std::time::Duration;

use chatbot_commands::sessioncmd;
use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::types::{LockScope, Locker, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_features::userlock::{InMemoryLocker, LockGuard};
use chatbot_platform::digest::log_ref;

use super::reply::Replies;
use super::userlock::{UserLocks, user_lock_key};

pub struct Basic<T> {
    pub replies: Arc<Replies<T>>,
    pub locks: UserLocks<T>,
}

impl<T: ReplyTransport + Send + Sync> PolicyReplier for Basic<T> {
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

impl<T: ReplyTransport + Send + Sync> Locker for Basic<T> {
    type Guard = LockGuard;

    async fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        ttl: Duration,
    ) -> Option<LockGuard> {
        self.locks.acquire_lock(context, scope, ttl).await
    }
}

impl<T: ReplyTransport + Send + Sync> sessioncmd::Runtime for Basic<T> {}

pub struct Quiet<T> {
    pub replies: Arc<Replies<T>>,
    pub locker: InMemoryLocker,
}

impl<T: ReplyTransport + Send + Sync> PolicyReplier for Quiet<T> {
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

impl<T: Send + Sync> Locker for Quiet<T> {
    type Guard = LockGuard;

    fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        _ttl: Duration,
    ) -> impl Future<Output = Option<LockGuard>> + Send {
        std::future::ready(self.acquire_now(context, scope))
    }
}

impl<T> Quiet<T> {
    fn acquire_now(&self, context: &MessageContext, scope: LockScope) -> Option<LockGuard> {
        let Some(key) = user_lock_key(context, scope) else {
            tracing::warn!(room = %context.room_id, user_id = %log_ref(&context.user_id), scope = scope.as_str(), "admin_session_target_lock_key_unavailable");
            return None;
        };
        match self.locker.acquire(&key, Duration::ZERO) {
            Ok(guard) => guard,
            Err(error) => {
                tracing::warn!(room = %context.room_id, user_id = %log_ref(&context.user_id), scope = scope.as_str(), error = &error as &(dyn std::error::Error + 'static), "admin_session_target_lock_acquire_failed");
                None
            }
        }
    }
}

impl<T: ReplyTransport + Send + Sync> sessioncmd::Runtime for Quiet<T> {}

pub struct Locking<T> {
    replies: Arc<Replies<T>>,
    locker: InMemoryLocker,
}

impl<T> Locking<T> {
    pub fn new(replies: Arc<Replies<T>>) -> Self {
        Self {
            replies,
            locker: InMemoryLocker::new(),
        }
    }

    pub fn basic(&self) -> Basic<T> {
        Basic {
            replies: Arc::clone(&self.replies),
            locks: UserLocks::new(self.locker.clone(), Arc::clone(&self.replies)),
        }
    }

    pub fn quiet(&self) -> Quiet<T> {
        Quiet {
            replies: Arc::clone(&self.replies),
            locker: self.locker.clone(),
        }
    }

    pub fn locker(&self) -> InMemoryLocker {
        self.locker.clone()
    }
}
