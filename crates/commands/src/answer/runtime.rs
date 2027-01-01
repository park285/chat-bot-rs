use std::fmt;
use std::future::Future;

use chatbot_emoticon::parse::CommandKind;
use chatbot_features::irisreply::{Delivery, Unconfirmed};
use chatbot_features::types::{GuardReporter, MessageContext, PolicyReplier};
use chatbot_observability::deliverylatency::Tracker;
use chatbot_quota::usage::{Content, StoredReply};

pub trait Runtime: GuardReporter + PolicyReplier + Send + Sync + 'static {
    type OutboxError: fmt::Display + Send + Sync;

    fn begin_generation(
        &self,
        context: &MessageContext,
        deadline: tokio::time::Instant,
    ) -> impl Future<Output = bool> + Send;

    fn begin_delivery(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn load_reply(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Result<Option<StoredReply>, Self::OutboxError>> + Send;

    fn stage_reply(
        &self,
        context: &MessageContext,
        staging: Staging,
    ) -> impl Future<Output = Result<StoredReply, Self::OutboxError>> + Send;

    fn mark_reply_delivered(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn clear_reply(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn send_answer(
        &self,
        context: &MessageContext,
        outgoing: Outgoing<'_>,
    ) -> impl Future<Output = Delivery> + Send;

    fn outbox_failure(
        &self,
        context: &MessageContext,
        error: &Self::OutboxError,
    ) -> impl Future<Output = ()> + Send;

    fn report_usage_failure(&self, context: &MessageContext) -> impl Future<Output = ()> + Send;

    fn report_unconfirmed(
        &self,
        context: &MessageContext,
        failure: Unconfirmed,
    ) -> impl Future<Output = ()> + Send;

    fn mention_answer(
        &self,
        context: &MessageContext,
        answer: String,
    ) -> impl Future<Output = String> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    pub context: &'a MessageContext,
    pub prompt: &'a str,
    pub kind: CommandKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staging {
    pub reply_text: String,
    pub content: Content,
}

#[derive(Clone, Copy)]
pub struct Outgoing<'a> {
    pub reply: &'a StoredReply,
    pub mention: bool,
    pub latency: Option<&'a Tracker>,
}
