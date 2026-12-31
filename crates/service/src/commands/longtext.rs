use chatbot_features::irisreply::{ReplyTransport, TextReply, client_request_id};
use chatbot_features::types::{IncomingMessage, MessageContext, ReplyCommand, ReplyPolicy};
use chatbot_inbox::Outcome;
use chatbot_media::longtext::{EventReader, Resolver, is_candidate};
use chatbot_platform::irisrequest::LONG_TEXT_ERROR;
use chatbot_quota::usage::{Content, Reply, ReplyState, Repository, StoredReply};
use chatbot_state::storage::webhook_inbox::CommandEffect;

use crate::reply::{Replies, ReplyError, confirmed};
use crate::scope::ReplyGuard;
use sqlitedb::WriteOptions;

use super::preferences::Preferences;

const UNAVAILABLE_KEY: &str = "bot.errors.long_text_unavailable";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restored {
    Unchanged,
    Text(String),
    Failed(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandShape {
    pub question: bool,
    pub thread_preference: bool,
}

pub struct LongText<'a, T, E> {
    pub replies: &'a Replies<T>,
    pub resolver: &'a Resolver<E>,
    pub ledger: &'a Repository,
    pub preferences: &'a Preferences,
}

impl<T: ReplyTransport, E: EventReader> LongText<'_, T, E> {
    pub async fn restore(
        &self,
        message: &IncomingMessage,
        meta: &mut MessageContext,
        shape: CommandShape,
    ) -> Restored {
        if !is_candidate(message) {
            return Restored::Unchanged;
        }
        let previous = match self.ledger.load_reply(&meta.canonical_message_id).await {
            Ok(previous) => previous,
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "long_text_ledger_load_failed"
                );
                return Restored::Failed(Outcome::Unknown);
            }
        };
        if let Some(stored) = previous.as_ref().filter(|stored| {
            stored.reply.content == Content::Notice
                && Some(stored.reply.client_request_id.as_str())
                    == client_request_id(meta, LONG_TEXT_ERROR, 0).as_deref()
        }) {
            return Restored::Failed(self.deliver(meta, stored).await);
        }
        self.restore_source(message, meta, shape).await
    }

    async fn restore_source(
        &self,
        message: &IncomingMessage,
        meta: &mut MessageContext,
        shape: CommandShape,
    ) -> Restored {
        match self.resolver.resolve(message).await {
            Ok(text) if text == message.text => Restored::Unchanged,
            Ok(text) => {
                tracing::info!(
                    preview_chars = message.text.chars().count(),
                    full_chars = text.chars().count(),
                    "long_text_restored"
                );
                Restored::Text(text)
            }
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "long_text_restore_failed"
                );
                Restored::Failed(self.fail(meta, shape).await)
            }
        }
    }

    async fn fail(&self, meta: &mut MessageContext, shape: CommandShape) -> Outcome {
        let previous = match self.ledger.load_reply(&meta.canonical_message_id).await {
            Ok(previous) => previous,
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "long_text_ledger_load_failed"
                );
                return Outcome::Unknown;
            }
        };
        if shape.question && previous.is_some() {
            return Outcome::Failed;
        }
        self.preferences
            .load(meta, shape.thread_preference, false)
            .await;
        let Some(client_request_id) = client_request_id(meta, LONG_TEXT_ERROR, 0) else {
            return Outcome::Unknown;
        };
        let (thread_id, thread_scope) =
            meta.outbound_thread().map_or((String::new(), 0), |thread| {
                (thread.thread_id_str().to_owned(), thread.scope)
            });
        let reply = Reply {
            canonical_message_id: meta.canonical_message_id.clone(),
            user_id: meta.user_id.clone(),
            room_id: meta.room_id.clone(),
            thread_id,
            thread_scope,
            client_request_id,
            rich_text: false,
            reply_text: self
                .replies
                .messages()
                .get_in(&meta.room_id, UNAVAILABLE_KEY, &[]),
            content: Content::Notice,
        };
        let submission = chatbot_quota::usage::Submission {
            claim: meta.inbox_claim.clone(),
            ..reply.into()
        };
        match self
            .ledger
            .stage_reply(submission, WriteOptions::default())
            .await
        {
            Ok(stored) if stored.reply.content == Content::Notice => {
                self.deliver(meta, &stored).await
            }
            Ok(_) => Outcome::Unknown,
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "long_text_ledger_stage_failed"
                );
                Outcome::Unknown
            }
        }
    }

    async fn send_notice(&self, meta: &MessageContext, reply: &Reply) -> Result<(), Outcome> {
        let command = ReplyCommand {
            room_id: reply.room_id.clone(),
            thread_id: reply.thread_id.clone(),
            client_request_id: reply.client_request_id.clone(),
            message: reply.reply_text.clone(),
            mention: None,
        };
        if !meta.begin_effect(CommandEffect::LongText, None).await {
            return Err(Outcome::Failed);
        }
        let attempt = ReplyGuard::committed(meta);
        let sent = confirmed(
            self.replies
                .sender()
                .send_text(attempt.handoff(&TextReply::plain(&command)), None)
                .await,
        );
        let outcome = sent.as_ref().err().map(ReplyError::outcome);
        attempt.finish(outcome.unwrap_or(Outcome::Success));
        self.replies
            .settle(sent, meta, ReplyPolicy::new("send_long_text_error_failed"));
        if outcome == Some(Outcome::Failed) {
            return Err(meta.not_sent(CommandEffect::LongText).await);
        }
        if let Some(outcome) = outcome {
            return Err(outcome);
        }
        if self
            .ledger
            .transition(
                &meta.canonical_message_id,
                chatbot_quota::usage::QuestionSettlement::Delivered,
                chatbot_quota::usage::SettlementOptions {
                    claim: meta.inbox_claim.clone(),
                    write: WriteOptions::default(),
                },
            )
            .await
            .is_err()
        {
            return Err(Outcome::Unknown);
        }
        Ok(())
    }

    async fn deliver(&self, meta: &MessageContext, stored: &StoredReply) -> Outcome {
        match stored.state {
            ReplyState::Finalized | ReplyState::Canceled => return Outcome::Permanent,
            ReplyState::Blocked => return Outcome::Unknown,
            ReplyState::Delivered => {}
            ReplyState::Staged => {
                if let Err(outcome) = self.send_notice(meta, &stored.reply).await {
                    return outcome;
                }
            }
        }
        if self
            .ledger
            .transition(
                &meta.canonical_message_id,
                chatbot_quota::usage::QuestionSettlement::Cleared,
                chatbot_quota::usage::SettlementOptions {
                    claim: meta.inbox_claim.clone(),
                    write: WriteOptions::default(),
                },
            )
            .await
            .is_err()
        {
            return Outcome::Failed;
        }
        Outcome::Permanent
    }
}
