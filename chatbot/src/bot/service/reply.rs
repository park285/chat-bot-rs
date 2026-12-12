use std::sync::Arc;

use thiserror::Error;

use crate::bot::irisreply::{
    DeliveryError, DeliveryOutcome, MarkdownTooLarge, ReplyTransport, Sender, TextReply,
    client_request_id,
};
use crate::bot::types::{
    MarkdownReplyCommand, MessageContext, PolicyReplier, ReplyCommand, ReplyMetric, ReplyObserver,
    ReplyPolicy,
};
use crate::messages::{Catalog, Param};
use crate::platform::observability::{Event, Metrics};

use super::mention::mention_reply_command;
use super::scope::ReplyAttempt;
use crate::inbox::Outcome;

const DEFAULT_FAILURE_LOG: &str = "send_reply_failed";

pub fn reply_command(meta: &MessageContext, message: &str) -> ReplyCommand {
    ReplyCommand {
        room_id: meta.room_id.clone(),
        message: message.to_owned(),
        client_request_id: client_request_id(meta, "reply", 0).unwrap_or_default(),
        thread_id: meta
            .outbound_thread()
            .map_or("", |thread| thread.thread_id_str())
            .to_owned(),
        mention: None,
    }
}

#[derive(Debug, Error)]
pub enum ReplyError {
    #[error("send iris reply")]
    Delivery(#[source] DeliveryError),
    #[error("confirm reply delivery: iris reported {}", .0.as_str())]
    Unconfirmed(DeliveryOutcome),
    #[error("render iris markdown reply")]
    TooLarge(#[source] MarkdownTooLarge),
}

impl ReplyError {
    pub fn outcome(&self) -> Outcome {
        match self {
            Self::Delivery(error) => delivery_outcome(error),
            Self::Unconfirmed(_) => Outcome::Unknown,
            Self::TooLarge(_) => Outcome::Permanent,
        }
    }

    pub const fn is_permanent(&self) -> bool {
        match self {
            Self::Delivery(error) => error.is_permanent(),
            Self::Unconfirmed(_) => false,
            Self::TooLarge(_) => true,
        }
    }
}

pub fn delivery_outcome(error: &DeliveryError) -> Outcome {
    match error {
        DeliveryError::Admission(error) if error.is_not_sent() && error.is_retryable() => {
            Outcome::Failed
        }
        DeliveryError::Conflict(error) if error.is_pre_handoff_conflict() => Outcome::Failed,
        DeliveryError::Failed { .. } | DeliveryError::NotAccepted { .. } => Outcome::Failed,
        DeliveryError::Admission(error) | DeliveryError::Conflict(error)
            if error.is_permanent() =>
        {
            Outcome::Permanent
        }
        DeliveryError::RoomNotJoined(_)
        | DeliveryError::MissingClientRequestId
        | DeliveryError::MixedImageBatch => Outcome::Permanent,
        _ => Outcome::Unknown,
    }
}

pub fn confirmed(result: Result<DeliveryOutcome, DeliveryError>) -> Result<(), ReplyError> {
    match result {
        Ok(outcome) if outcome.is_confirmed() => Ok(()),
        Ok(outcome) => Err(ReplyError::Unconfirmed(outcome)),
        Err(error) => Err(ReplyError::Delivery(error)),
    }
}

struct Observed<'a>(&'a Metrics);

impl ReplyObserver for Observed<'_> {
    fn observe_reply(&self, metric: ReplyMetric) {
        self.0.count(match metric {
            ReplyMetric::UsageReply => Event::BotUsageReply,
            ReplyMetric::AnswerReply => Event::BotAnswerReply,
            ReplyMetric::ReplyFailure => Event::BotReplyFailure,
        });
    }
}

pub struct Replies<T> {
    sender: Sender<T>,
    messages: Arc<Catalog>,
    metrics: Arc<Metrics>,
}

impl<T> Replies<T> {
    pub const fn new(sender: Sender<T>, messages: Arc<Catalog>, metrics: Arc<Metrics>) -> Self {
        Self {
            sender,
            messages,
            metrics,
        }
    }

    pub const fn sender(&self) -> &Sender<T> {
        &self.sender
    }

    pub fn messages(&self) -> &Catalog {
        &self.messages
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub fn message(&self, key: &str, params: &[Param<'_>]) -> String {
        self.messages.get(key, params)
    }

    pub fn settle(
        &self,
        result: Result<(), ReplyError>,
        meta: &MessageContext,
        policy: ReplyPolicy,
    ) -> bool {
        let delivered = result.is_ok();
        policy.observe(delivered, &Observed(&self.metrics));
        if let Err(error) = result {
            let failure_log = if policy.failure_log.is_empty() {
                DEFAULT_FAILURE_LOG
            } else {
                policy.failure_log
            };
            tracing::error!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "{failure_log}");
        }
        delivered
    }
}

impl<T: ReplyTransport> Replies<T> {
    pub async fn send_reply(
        &self,
        meta: &MessageContext,
        message: &str,
        phase: &str,
    ) -> Result<(), ReplyError> {
        let mut command = reply_command(meta, message);
        if !phase.is_empty() {
            command.client_request_id = client_request_id(meta, phase, 0).unwrap_or_default();
        }
        self.send_command(&command).await
    }

    pub async fn send_command(&self, command: &ReplyCommand) -> Result<(), ReplyError> {
        let attempt = ReplyAttempt::start();
        let result = confirmed(
            self.sender
                .send_text(&TextReply::plain(command), None)
                .await,
        );
        attempt.finish(
            result
                .as_ref()
                .err()
                .map_or(Outcome::Success, ReplyError::outcome),
        );
        result
    }

    pub async fn send_markdown(
        &self,
        meta: &MessageContext,
        markdown: &str,
    ) -> Result<(), ReplyError> {
        let open_chat = meta.is_open_chat();
        let command = MarkdownReplyCommand {
            room_id: meta.room_id.clone(),
            markdown: markdown.to_owned(),
            client_request_id: client_request_id(meta, "markdown", 0).unwrap_or_default(),
            thread_id: meta
                .outbound_thread()
                .map_or("", |thread| thread.thread_id_str())
                .to_owned(),
            mention: None,
            open_chat,
            plaintext: !open_chat,
        };
        let attempt = ReplyAttempt::start();
        let result = match TextReply::render_markdown(&command) {
            Ok(reply) => confirmed(self.sender.send_text(&reply, None).await),
            Err(error) => Err(ReplyError::TooLarge(error)),
        };
        attempt.finish(
            result
                .as_ref()
                .err()
                .map_or(Outcome::Success, ReplyError::outcome),
        );
        result
    }

    pub async fn send_markdown_with_policy(
        &self,
        meta: &MessageContext,
        markdown: &str,
        policy: ReplyPolicy,
    ) -> bool {
        let result = self.send_markdown(meta, markdown).await;
        self.settle(result, meta, policy)
    }

    pub async fn send_message(
        &self,
        meta: &MessageContext,
        key: &str,
        failure_log: &'static str,
    ) -> bool {
        let policy = ReplyPolicy::new(failure_log);
        self.send_message_with_policy(meta, key, policy).await
    }

    pub async fn send_message_with_policy(
        &self,
        meta: &MessageContext,
        key: &str,
        policy: ReplyPolicy,
    ) -> bool {
        let message = self.message(key, &[]);
        let result = self.send_reply(meta, &message, policy.request_phase).await;
        self.settle(result, meta, policy)
    }

    pub async fn send_mention(
        &self,
        meta: &MessageContext,
        canonical_nickname: &str,
        failure_log: &'static str,
    ) {
        let Some(command) = mention_reply_command(meta, canonical_nickname) else {
            return;
        };
        if let Err(error) = self.send_command(&command).await {
            tracing::warn!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "{failure_log}");
        }
    }
}

impl<T: ReplyTransport + Send + Sync> PolicyReplier for Replies<T> {
    async fn send_reply_with_policy(
        &self,
        context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> bool {
        let result = self
            .send_reply(context, message, policy.request_phase)
            .await;
        self.settle(result, context, policy)
    }
}
