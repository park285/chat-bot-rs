use std::future::Future;

use crate::bot::irisreply::{ReplyTransport, client_request_id, image_reply_command};
use crate::bot::questionhelp::{Card, LimitError, Limiter};
use crate::bot::service::reply::{Replies, ReplyError, reply_command};
use crate::bot::types::{MessageContext, ReplyMetric, ReplyPolicy};
use crate::inbox::Outcome;
use crate::platform::digest::log_ref;
use crate::platform::observability::Event;

use super::preferences::StatusBoard;
use crate::bot::service::scope::ReplyAttempt;

const CARD_MIME_TYPE: &str = "image/png";

pub trait CardGate: Sync {
    type Error: std::error::Error + Send + 'static;

    fn allow(
        &self,
        room_id: &str,
        user_id: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;
}

impl CardGate for Limiter {
    type Error = LimitError;

    async fn allow(&self, room_id: &str, user_id: &str) -> Result<bool, LimitError> {
        Self::allow(self, room_id, user_id).await
    }
}

pub fn help_client_request_id(meta: &MessageContext, part: &str) -> String {
    client_request_id(meta, &format!("question-help-{part}"), 0).unwrap_or_default()
}

const fn usage_policy(on_success: Option<ReplyMetric>, failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy {
        request_phase: "",
        failure_log,
        on_success,
        on_failure: None,
    }
}

pub struct HelpCards<'a, G> {
    pub cards: &'a [Card],
    pub gate: &'a G,
}

pub struct QuestionHelp<'a, T, G> {
    pub replies: &'a Replies<T>,
    pub board: StatusBoard<'a>,
    pub cards: Option<HelpCards<'a, G>>,
}

impl<T: ReplyTransport, G: CardGate> QuestionHelp<'_, T, G> {
    pub async fn ask_usage(self, meta: &mut MessageContext, text_only: bool) -> Outcome {
        self.replies.metrics().count(Event::BotAskAccepted);
        match &self.cards {
            Some(cards) if !text_only && self.allow_cards(cards.gate, meta).await => {
                self.with_cards(meta, cards.cards).await
            }
            _ => self.plaintext(meta).await,
        }
    }

    async fn plaintext(&self, meta: &mut MessageContext) -> Outcome {
        let text = self.board.render(meta, true).await;
        let sent = self.send_text(meta, &text, "plaintext").await;
        self.outcome(
            sent,
            meta,
            usage_policy(Some(ReplyMetric::UsageReply), "send_usage_message_failed"),
        )
    }

    async fn with_cards(&self, meta: &mut MessageContext, cards: &[Card]) -> Outcome {
        let text = self.board.render(meta, false).await;
        let sent = self.send_text(meta, &text, "status").await;
        let outcome = self.outcome(sent, meta, usage_policy(None, "send_usage_message_failed"));
        if outcome != Outcome::Success {
            return outcome;
        }
        let sent = self.send_cards(meta, cards).await;
        self.outcome(
            sent,
            meta,
            usage_policy(Some(ReplyMetric::UsageReply), "send_usage_cards_failed"),
        )
    }

    fn outcome(
        &self,
        sent: Result<(), ReplyError>,
        meta: &MessageContext,
        policy: ReplyPolicy,
    ) -> Outcome {
        let outcome = sent
            .as_ref()
            .err()
            .map_or(Outcome::Success, ReplyError::outcome);
        self.replies.settle(sent, meta, policy);
        outcome
    }

    async fn allow_cards(&self, gate: &G, meta: &MessageContext) -> bool {
        match gate.allow(&meta.room_id, &meta.user_id).await {
            Ok(true) => true,
            Ok(false) => {
                self.replies
                    .metrics()
                    .count(Event::QuestionHelpCardsThrottled);
                false
            }
            Err(error) => {
                tracing::warn!(
                    room = %meta.room_id,
                    user_id = %log_ref(&meta.user_id),
                    error = &error as &(dyn std::error::Error + 'static),
                    "question_help_card_limit_failed"
                );
                false
            }
        }
    }

    async fn send_text(
        &self,
        meta: &MessageContext,
        text: &str,
        part: &str,
    ) -> Result<(), ReplyError> {
        let command = crate::bot::types::ReplyCommand {
            client_request_id: help_client_request_id(meta, part),
            ..reply_command(meta, text)
        };
        meta.check_reply().await?;
        self.replies.send_command(&command).await
    }

    async fn send_cards(&self, meta: &MessageContext, cards: &[Card]) -> Result<(), ReplyError> {
        meta.check_reply().await?;
        let commands: Vec<_> = cards
            .iter()
            .map(|card| crate::bot::types::ImageReplyCommand {
                client_request_id: help_client_request_id(meta, &card.id),
                ..image_reply_command(meta, card.data.into(), CARD_MIME_TYPE.to_owned())
            })
            .collect();
        let attempt = ReplyAttempt::start();
        let result = self
            .replies
            .sender()
            .send_images(&commands, None)
            .await
            .map_err(ReplyError::Delivery);
        attempt.finish(
            result
                .as_ref()
                .err()
                .map_or(Outcome::Success, ReplyError::outcome),
        );
        result
    }
}
