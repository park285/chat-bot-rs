use std::time::Duration;

use chatbot_features::irisreply::{ReplyTransport, client_request_id, image_reply_command};
use chatbot_features::questionhelp::Card;
use chatbot_features::types::{MessageContext, ReplyPolicy};
use chatbot_inbox::Outcome;
use chatbot_observability::Event;

use crate::reply::{Replies, ReplyError, reply_command};

use super::preferences::StatusBoard;
use crate::scope::ReplyGuard;
use crate::windows::{Reservation, Windows};

const CARD_MIME_TYPE: &str = "image/png";
const CARD_WINDOW: Duration = Duration::from_mins(1);

pub fn help_client_request_id(meta: &MessageContext, part: &str) -> String {
    client_request_id(meta, &format!("question-help-{part}"), 0).unwrap_or_default()
}

#[derive(Clone, Copy)]
pub struct HelpCards<'a> {
    pub cards: &'a [Card],
    pub windows: &'a Windows,
}

impl HelpCards<'_> {
    pub fn allow(self, meta: &MessageContext) -> bool {
        self.windows
            .reserve(meta.room_id.trim(), meta.user_id.trim(), CARD_WINDOW)
            .map(Reservation::keep)
            .is_some()
    }
}

pub struct QuestionHelp<'a, T> {
    pub replies: &'a Replies<T>,
    pub board: StatusBoard<'a>,
    pub cards: Option<HelpCards<'a>>,
}

impl<T: ReplyTransport> QuestionHelp<'_, T> {
    pub async fn ask_usage(self, meta: &mut MessageContext, text_only: bool) -> Outcome {
        self.replies.metrics().count(Event::BotAskAccepted);
        let outcome = self.deliver(meta, text_only).await;
        if outcome == Outcome::Success {
            self.replies.metrics().count(Event::BotUsageReply);
        }
        outcome
    }

    async fn deliver(&self, meta: &mut MessageContext, text_only: bool) -> Outcome {
        let cards = self
            .cards
            .filter(|cards| !text_only && self.allow_cards(*cards, meta))
            .map(|cards| cards.cards);
        let text = self.board.render(meta, cards.is_none()).await;
        let phase = if cards.is_some() {
            "status"
        } else {
            "plaintext"
        };
        let sent = self.send_text(meta, &text, phase).await;
        let outcome = self.outcome(sent, meta, ReplyPolicy::new("send_usage_message_failed"));
        let Some(cards) = cards.filter(|_| outcome == Outcome::Success) else {
            return outcome;
        };
        let sent = self.send_cards(meta, cards).await;
        self.outcome(sent, meta, ReplyPolicy::new("send_usage_cards_failed"))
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

    fn allow_cards(&self, cards: HelpCards<'_>, meta: &MessageContext) -> bool {
        let allowed = cards.allow(meta);
        if !allowed {
            self.replies
                .metrics()
                .count(Event::QuestionHelpCardsThrottled);
        }
        allowed
    }

    async fn send_text(
        &self,
        meta: &MessageContext,
        text: &str,
        part: &str,
    ) -> Result<(), ReplyError> {
        let command = chatbot_features::types::ReplyCommand {
            client_request_id: help_client_request_id(meta, part),
            ..reply_command(meta, text)
        };
        self.replies.send_command(meta.handoff(&command)).await
    }

    async fn send_cards(&self, meta: &MessageContext, cards: &[Card]) -> Result<(), ReplyError> {
        let commands: Vec<_> = cards
            .iter()
            .map(|card| chatbot_features::types::ImageReplyCommand {
                client_request_id: help_client_request_id(meta, &card.id),
                ..image_reply_command(meta, card.data.into(), CARD_MIME_TYPE.to_owned())
            })
            .collect();
        let attempt = ReplyGuard::pending(Some(meta));
        let result = self
            .replies
            .sender()
            .send_images(attempt.handoff(&commands), None)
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
