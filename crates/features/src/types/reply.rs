use std::future::Future;
use std::pin::Pin;

use chatbot_guard::promptguard::CheckError;
use tokio_util::bytes::Bytes;

use super::context::MessageContext;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionTarget {
    pub user_id: i64,
    pub nickname: String,
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyCommand {
    pub room_id: String,
    pub message: String,
    pub client_request_id: String,
    pub thread_id: String,
    pub mention: Option<MentionTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownReplyCommand {
    pub room_id: String,
    pub markdown: String,
    pub client_request_id: String,
    pub thread_id: String,
    pub mention: Option<MentionTarget>,
    pub open_chat: bool,
    pub plaintext: bool,
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageReplyCommand {
    pub room_id: String,
    pub image_data: Bytes,
    pub mime_type: String,
    pub client_request_id: String,
    pub thread_id: String,
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReplyCommand {
    pub room_id: String,
    pub file_name: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub client_request_id: String,
    pub thread_id: String,
}

pub trait HandoffGuard: Sync {
    fn permits(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;

    fn retrying_unsent(&self) {}
}

pub struct Handoff<'a, T> {
    pub command: T,
    pub guard: Option<&'a dyn HandoffGuard>,
}

impl<T> From<T> for Handoff<'_, T> {
    fn from(command: T) -> Self {
        Self {
            command,
            guard: None,
        }
    }
}

impl HandoffGuard for MessageContext {
    fn permits(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async {
            if let Some(claim) = &self.inbox_claim
                && let Err(error) = claim.check(&self.canonical_message_id).await
            {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "reply_claim_rejected"
                );
                return false;
            }
            true
        })
    }
}

impl MessageContext {
    pub fn handoff<T>(&self, command: T) -> Handoff<'_, T> {
        Handoff {
            command,
            guard: self.inbox_claim.as_ref().map(|_| self as &dyn HandoffGuard),
        }
    }
}

pub type GuardedImage<E> = Option<Result<(), E>>;

pub trait ReplySender: Sync {
    type Error;

    fn send_guarded_image(
        &self,
        handoff: Handoff<'_, ImageReplyCommand>,
    ) -> impl Future<Output = GuardedImage<Self::Error>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyPolicy {
    pub request_phase: &'static str,
    pub failure_log: &'static str,
    pub effect_committed: bool,
}

impl ReplyPolicy {
    pub const fn new(failure_log: &'static str) -> Self {
        Self {
            request_phase: "",
            failure_log,
            effect_committed: false,
        }
    }
}

pub trait PolicyReplier: Sync {
    fn send_reply_with_policy(
        &self,
        context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send;
}

pub trait GuardReporter: Sync {
    fn guard_failure(
        &self,
        context: &MessageContext,
        error: &CheckError,
    ) -> impl Future<Output = ()> + Send;
}

pub trait QueueNotifier: Sync {
    fn notify_queue_full(
        &self,
        context: &MessageContext,
        message_key: &'static str,
        failure_log: &'static str,
    ) -> impl Future<Output = ()> + Send;
}
