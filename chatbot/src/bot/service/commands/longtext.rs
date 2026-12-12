use crate::bot::irisreply::ReplyTransport;
use crate::bot::irisreply::client_request_id;
use crate::bot::longtext::{EventReader, Resolver, is_candidate};
use crate::bot::service::reply::Replies;
use crate::bot::types::{IncomingMessage, MessageContext, ReplyCommand, ReplyPolicy};
use crate::bot::usage::{Content, Reply, ReplyState, Repository, StoredReply};
use crate::inbox::Outcome;
use sqlitedb::WriteOptions;

use super::preferences::Preferences;

const UNAVAILABLE_KEY: &str = "bot.errors.long_text_unavailable";
const ERROR_PHASE: &str = "long-text-error";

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
        let Ok(previous) = self.ledger.load_reply(&meta.canonical_message_id).await else {
            return Restored::Failed(Outcome::Unknown);
        };
        if let Some(stored) = previous.as_ref().filter(|stored| {
            stored.reply.content == Content::Notice
                && Some(stored.reply.client_request_id.as_str())
                    == client_request_id(meta, ERROR_PHASE, 0).as_deref()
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
        let Ok(previous) = self.ledger.load_reply(&meta.canonical_message_id).await else {
            return Outcome::Unknown;
        };
        if shape.question && previous.is_some() {
            return Outcome::Failed;
        }
        self.preferences
            .load(meta, shape.thread_preference, false)
            .await;
        let Some(client_request_id) = client_request_id(meta, ERROR_PHASE, 0) else {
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
            reply_text: self.replies.message(UNAVAILABLE_KEY, &[]),
            content: Content::Notice,
        };
        match self
            .ledger
            .stage_reply(reply, WriteOptions::default())
            .await
        {
            Ok(stored) if stored.reply.content == Content::Notice => {
                self.deliver(meta, &stored).await
            }
            Ok(_) | Err(_) => Outcome::Unknown,
        }
    }

    async fn deliver(&self, meta: &MessageContext, stored: &StoredReply) -> Outcome {
        match stored.state {
            ReplyState::Finalized | ReplyState::Canceled => return Outcome::Permanent,
            ReplyState::Blocked => return Outcome::Unknown,
            ReplyState::Delivered => {}
            ReplyState::Staged => {
                let reply = &stored.reply;
                let command = ReplyCommand {
                    room_id: reply.room_id.clone(),
                    thread_id: reply.thread_id.clone(),
                    client_request_id: reply.client_request_id.clone(),
                    message: reply.reply_text.clone(),
                    mention: None,
                };
                let sent = self.replies.send_command(&command).await;
                let outcome = sent
                    .as_ref()
                    .err()
                    .map(super::super::reply::ReplyError::outcome);
                self.replies
                    .settle(sent, meta, ReplyPolicy::new("send_long_text_error_failed"));
                if let Some(outcome) = outcome {
                    return outcome;
                }
                if self
                    .ledger
                    .mark_reply_delivered(&meta.canonical_message_id, WriteOptions::default())
                    .await
                    .is_err()
                {
                    return Outcome::Failed;
                }
            }
        }
        if self
            .ledger
            .clear_reply(&meta.canonical_message_id, WriteOptions::default())
            .await
            .is_err()
        {
            return Outcome::Failed;
        }
        Outcome::Permanent
    }
}
