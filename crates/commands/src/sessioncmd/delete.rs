use chatbot_features::types::{LockScope, MessageContext};
use chatbot_session::SessionError;
use sqlitedb::WriteOptions;

use super::commands::{INVALID_NUMBER, NOT_FOUND, parse_seq};
use super::transaction::{self, OwnedSession};
use super::{COMMAND_LOCK_TIMEOUT, Controller, Error, Runtime, owner, with_session};

pub(super) const MAX_DELETE_SEQS: usize = 20;

pub(super) fn parse_delete_seqs(prompt: &str) -> Option<Vec<i64>> {
    let mut seqs = Vec::new();
    for field in prompt.split_whitespace() {
        let seq = parse_seq(field)?;
        if !seqs.contains(&seq) {
            seqs.push(seq);
        }
    }
    (!seqs.is_empty() && seqs.len() <= MAX_DELETE_SEQS).then_some(seqs)
}

enum Deleted {
    Done(i64),
    NotFound,
    Failed,
}

impl<R: Runtime> Controller<R> {
    pub async fn delete(&self, context: &MessageContext, prompt: &str) {
        let Some(seqs) = parse_delete_seqs(prompt) else {
            let failure_log = "send_session_delete_invalid_number_message_failed";
            return self.reply_key(context, INVALID_NUMBER, failure_log).await;
        };
        let Some(_session) = self.session_lock(context).await else {
            return;
        };
        let mut lines = Vec::with_capacity(seqs.len());
        for seq in seqs {
            let deleted = self.delete_one(context, seq).await;
            lines.push(self.deleted_line(context, &deleted));
        }
        let failure_log = "send_session_delete_result_message_failed";
        self.reply(context, &lines.join("\n"), failure_log).await;
    }

    fn deleted_line(&self, context: &MessageContext, deleted: &Deleted) -> String {
        match deleted {
            Deleted::Done(seq) => {
                self.messages
                    .get_in(&context.room_id, "bot.session.delete_done", &[("Seq", seq)])
            }
            Deleted::NotFound => self.messages.get_in(&context.room_id, NOT_FOUND, &[]),
            Deleted::Failed => self.messages.get_in(
                &context.room_id,
                "bot.session.errors.delete_retry_required",
                &[],
            ),
        }
    }

    async fn delete_one(&self, context: &MessageContext, seq: i64) -> Deleted {
        let metadata = match self.stores.metadata.get_by_seq(owner(context), seq).await {
            Ok(metadata) => metadata,
            Err(SessionError::MetadataNotFound) => return Deleted::NotFound,
            Err(error) => {
                tracing::warn!(room = %context.room_id, seq, error = &error as &(dyn std::error::Error + 'static), "session_delete_lookup_failed");
                return Deleted::Failed;
            }
        };
        let target = with_session(context, &metadata.session_id);
        let ask = self
            .runtime
            .acquire_lock(&target, LockScope::Ask, COMMAND_LOCK_TIMEOUT);
        let Some(_ask) = ask.await else {
            return Deleted::Failed;
        };
        let draw = self
            .runtime
            .acquire_lock(&target, LockScope::Draw, COMMAND_LOCK_TIMEOUT);
        let Some(_draw) = draw.await else {
            return Deleted::Failed;
        };
        let session = OwnedSession {
            room: target.room_id,
            user: target.user_id,
            session: metadata.session_id,
        };
        let session_id = session.session.clone();
        let deleted = self
            .stores
            .db
            .write(WriteOptions::default(), move |tx| {
                transaction::delete(tx, &session)
            })
            .await
            .map_err(Error::from_write);
        match deleted {
            Ok(()) => Deleted::Done(seq),
            Err(error) => {
                tracing::warn!(%session_id, error = &error as &(dyn std::error::Error + 'static), "session_delete_failed");
                Deleted::Failed
            }
        }
    }
}
