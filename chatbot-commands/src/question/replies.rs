use std::time::Duration;

use chatbot_features::irisreply::{
    answer_client_request_id, artifact_client_request_id, client_request_id,
};
use chatbot_features::types::{MessageContext, ReplyReceipt};
use chatbot_features::usage::{self, Content, QuestionSettlement, Reply, Repository, StoredReply};
use chatbot_platform::digest::log_ref;
use sqlitedb::{Priority, WriteOptions};
use tokio::time::{Instant, timeout_at};

use super::error::{Error, SettlementFailed};
use super::presentation::STATUS_UNAVAILABLE;
use super::stage::ReplyStage;
use crate::sessioncmd::submission;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    pub lookup: Duration,
    pub write: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub rich_text: bool,
    pub reply_text: String,
    pub content: Content,
}

#[derive(Clone)]
pub struct Replies {
    repository: Repository,
    timeouts: Timeouts,
}

impl Replies {
    pub const fn new(repository: Repository, timeouts: Timeouts) -> Self {
        Self {
            repository,
            timeouts,
        }
    }

    pub fn lookup_deadline(&self) -> Instant {
        Instant::now() + self.timeouts.lookup
    }

    pub fn write_deadline(&self) -> Instant {
        Instant::now() + self.timeouts.write
    }

    pub async fn usage_status(&self, user_id: &str, deadline: Instant) -> String {
        match timeout_at(deadline, self.repository.daily_usage(user_id)).await {
            Ok(Ok(daily)) => format!("{} 토큰", daily.tokens),
            Ok(Err(_)) | Err(_) => STATUS_UNAVAILABLE.to_owned(),
        }
    }

    pub async fn has_reply(&self, meta: &MessageContext) -> Result<bool, Error> {
        let found = timeout_at(
            self.write_deadline(),
            self.repository.has_reply(&meta.canonical_message_id),
        )
        .await;
        flatten(found)
            .inspect_err(|error| record_failure(&meta.user_id, &meta.canonical_message_id, error))
    }

    pub async fn load_reply(&self, meta: &MessageContext) -> Result<Option<StoredReply>, Error> {
        if meta.canonical_message_id.trim().is_empty() {
            return Ok(None);
        }
        let deadline = self.write_deadline();
        let stored = self.load(meta, deadline).await?;
        if stored.as_ref().is_some_and(is_notice) {
            return Ok(stored);
        }
        let guarded = timeout_at(
            deadline,
            self.repository
                .check_session_reply_allowed(&meta.active_session_id),
        )
        .await;
        flatten(guarded).inspect_err(|error| {
            record_failure(&meta.user_id, &meta.canonical_message_id, error);
        })?;
        Ok(stored)
    }

    async fn load(
        &self,
        meta: &MessageContext,
        deadline: Instant,
    ) -> Result<Option<StoredReply>, Error> {
        let loaded = timeout_at(
            deadline,
            self.repository.load_reply(&meta.canonical_message_id),
        )
        .await;
        flatten(loaded)
            .inspect_err(|error| record_failure(&meta.user_id, &meta.canonical_message_id, error))
    }

    pub async fn stage_reply(
        &self,
        meta: &MessageContext,
        draft: Draft,
        stage: Option<&ReplyStage>,
    ) -> Result<StoredReply, Error> {
        let reply = staged_reply(meta, draft)?;
        let options = WriteOptions {
            deadline: Some(self.write_deadline()),
            ..WriteOptions::default()
        };
        if let Some(stage) = stage {
            stage.mark_started();
        }
        let mut submission = match &meta.session_plan {
            Some(plan) if reply.content.answer().is_some() => submission(plan.clone(), reply),
            _ => reply.into(),
        };
        submission.claim = meta.inbox_claim.clone();
        self.repository
            .stage_reply(submission, options)
            .await
            .map_err(Error::Usage)
            .inspect_err(|error| {
                if !error.is_thread_binding_permanent() {
                    record_failure(&meta.user_id, &meta.canonical_message_id, error);
                }
            })
    }

    pub async fn mark_delivered(&self, meta: &MessageContext) -> Result<(), SettlementFailed> {
        self.settle(
            meta.into(),
            QuestionSettlement::Delivered,
            self.write_deadline(),
        )
        .await
    }

    pub async fn clear(&self, meta: &MessageContext) -> Result<(), SettlementFailed> {
        self.settle(
            meta.into(),
            QuestionSettlement::Cleared,
            self.write_deadline(),
        )
        .await
    }

    pub async fn block(&self, meta: &MessageContext) -> Result<(), SettlementFailed> {
        self.settle(
            meta.into(),
            QuestionSettlement::Blocked,
            self.write_deadline(),
        )
        .await
    }

    pub async fn settle(
        &self,
        receipt: ReplyReceipt,
        action: QuestionSettlement,
        deadline: Instant,
    ) -> Result<(), SettlementFailed> {
        let options = usage::SettlementOptions {
            claim: receipt.claim,
            write: WriteOptions {
                priority: Priority::High,
                deadline: Some(deadline),
            },
        };
        self.repository
            .transition(&receipt.canonical_message_id, action, options)
            .await
            .map_err(|error| {
                record_failure(&receipt.user_id, &receipt.canonical_message_id, &error);
                SettlementFailed
            })?;
        if action == QuestionSettlement::Blocked {
            tracing::error!(
                canonical_message_id = %receipt.canonical_message_id,
                user_id = %log_ref(&receipt.user_id),
                "question_reply_delivery_conflict"
            );
        }
        Ok(())
    }
}

fn staged_reply(meta: &MessageContext, draft: Draft) -> Result<Reply, Error> {
    let identity = [&meta.canonical_message_id, &meta.user_id, &meta.room_id];
    if identity.iter().any(|field| field.trim().is_empty()) {
        return Err(Error::IdentityRequired);
    }
    let mut content = draft.content;
    let client_request_id = match &mut content {
        Content::Notice => client_request_id(meta, "reply", 0).unwrap_or_default(),
        Content::Answer(answer) => {
            answer.active_session_id.clone_from(&meta.active_session_id);
            meta.session_thread_key()
                .unwrap_or_default()
                .clone_into(&mut answer.session_thread_id);
            answer.artifact.as_ref().map_or_else(
                || answer_client_request_id(meta).unwrap_or_default(),
                |prepared| artifact_client_request_id(meta, prepared).unwrap_or_default(),
            )
        }
    };
    let (thread_id, thread_scope) = meta
        .outbound_thread()
        .map_or(("", 0), |thread| (thread.thread_id_str(), thread.scope));
    Ok(Reply {
        canonical_message_id: meta.canonical_message_id.clone(),
        user_id: meta.user_id.clone(),
        room_id: meta.room_id.clone(),
        thread_id: thread_id.to_owned(),
        thread_scope,
        client_request_id,
        rich_text: draft.rich_text,
        reply_text: draft.reply_text,
        content,
    })
}

fn is_notice(stored: &StoredReply) -> bool {
    stored.reply.content == Content::Notice
}

fn flatten<T, E>(outcome: Result<Result<T, usage::Error>, E>) -> Result<T, Error> {
    match outcome {
        Ok(result) => result.map_err(Error::Usage),
        Err(_) => Err(Error::LookupExpired),
    }
}

fn record_failure(
    user_id: &str,
    canonical_message_id: &str,
    error: &(dyn std::error::Error + 'static),
) {
    tracing::error!(
        error = error,
        user_id = %log_ref(user_id),
        canonical_message_id,
        "question_usage_record_failed"
    );
}
