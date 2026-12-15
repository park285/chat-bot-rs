use std::future::Future;

use tokio_util::bytes::Bytes;

use super::MessageContext;
use crate::platform::promptguard::CheckError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionTarget {
    pub user_id: i64,
    pub nickname: String,
}

#[cfg_attr(test, derive(Default))]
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

#[cfg_attr(test, derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageReplyCommand {
    pub room_id: String,
    pub image_data: Bytes,
    pub mime_type: String,
    pub client_request_id: String,
    pub thread_id: String,
}

#[cfg_attr(test, derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReplyCommand {
    pub room_id: String,
    pub file_name: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub client_request_id: String,
    pub thread_id: String,
}

pub trait ReplySender: Sync {
    type Error;

    fn send_image_reply(
        &self,
        command: ImageReplyCommand,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReplyMetric {
    UsageReply,
    AnswerReply,
    ReplyFailure,
}

pub trait ReplyObserver {
    fn observe_reply(&self, metric: ReplyMetric);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyPolicy {
    pub request_phase: &'static str,
    pub failure_log: &'static str,
    pub on_success: Option<ReplyMetric>,
    pub on_failure: Option<ReplyMetric>,
}

impl ReplyPolicy {
    pub const fn new(failure_log: &'static str) -> Self {
        Self {
            request_phase: "",
            failure_log,
            on_success: None,
            on_failure: None,
        }
    }

    pub fn observe(&self, delivered: bool, observer: &impl ReplyObserver) {
        let metric = if delivered {
            self.on_success
        } else {
            self.on_failure
        };
        if let Some(metric) = metric {
            observer.observe_reply(metric);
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
