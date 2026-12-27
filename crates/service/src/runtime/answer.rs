use chatbot_commands::answer::{self, Outgoing, Staging};
use chatbot_commands::question::{self, Draft};
use chatbot_features::irisreply::{Delivery, ReplyTransport, Unconfirmed};
use chatbot_features::types::MessageContext;
use chatbot_inbox::Outcome;
use chatbot_observability::labels::ThreadBindingCode;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::{self, Content, ReplyState, StoredReply};
use chatbot_state::storage::webhook_inbox::CommandEffect;
use tokio_util::task::TaskTracker;

use crate::mention::prepare_mentioned_answer;
use crate::scope::{Attribution, ReplyAttempt};
use crate::staged;

use super::super::core::Handle;
use super::super::mention::canonical_nickname;
use super::super::ports::Ports;
use super::super::reply::Replies;
use super::{GENERATION_FAILED_KEY, QuestionSettlement};

fn canceled_with_session(stored: &StoredReply) -> bool {
    stored.state == ReplyState::Canceled
        && stored
            .reply
            .content
            .answer()
            .is_some_and(|answer| !answer.active_session_id.is_empty())
}

pub async fn settle_detached(
    tracker: &TaskTracker,
    questions: &question::Replies,
    context: &MessageContext,
    settlement: QuestionSettlement,
) -> bool {
    let questions = questions.clone();
    let receipt = chatbot_features::types::ReplyReceipt::from(context);
    let (deadline, pending) = Attribution::defer_receipt(questions.write_deadline());
    tracker
        .spawn(async move {
            let applied = questions
                .settle(receipt, settlement, deadline)
                .await
                .is_ok();
            if let Some(sender) = pending {
                let _ = sender.send(if applied {
                    Outcome::Success
                } else {
                    Outcome::Failed
                });
            }
            applied
        })
        .await
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorReply<'a> {
    ThreadBinding {
        sqlstate: &'a str,
    },
    Notice {
        key: &'static str,
        failure_log: &'static str,
    },
    Unreported,
}

impl<'a> ErrorReply<'a> {
    pub fn of(error: &'a question::Error) -> Self {
        if error.is_thread_binding_permanent() {
            let sqlstate = match error.usage() {
                Some(usage::Error::Binding(source)) => source.thread_binding_sql_state(),
                _ => None,
            };
            return Self::ThreadBinding {
                sqlstate: sqlstate.unwrap_or_default(),
            };
        }
        match error.usage() {
            Some(usage::Error::SessionDeletionInProgress) => Self::Notice {
                key: "bot.session.errors.delete_retry_required",
                failure_log: "send_session_deletion_in_progress_message_failed",
            },
            Some(usage::Error::SessionDeleted) => Self::Notice {
                key: "bot.session.errors.deleted_active",
                failure_log: "send_deleted_active_session_message_failed",
            },
            _ => Self::Unreported,
        }
    }
}

const fn sent_outcome(sent: bool) -> Outcome {
    if sent {
        Outcome::Permanent
    } else {
        Outcome::Failed
    }
}

impl<P: Ports> Handle<P> {
    async fn artifact_mention(&self, context: &MessageContext, outgoing: &Outgoing<'_>) -> bool {
        if !outgoing.mention
            || outgoing
                .reply
                .reply
                .content
                .answer()
                .is_none_or(|answer| answer.artifact.is_none())
        {
            return false;
        }
        matches!(
            self.send_sender_mention(context, "send_answer_mention_failed")
                .await,
            Some(Outcome::Success | Outcome::Unknown)
        )
    }

    pub async fn settle_question(
        &self,
        context: &MessageContext,
        settlement: QuestionSettlement,
    ) -> bool {
        settle_detached(&self.settlements, &self.questions, context, settlement).await
    }
}

impl<T: ReplyTransport> Replies<T> {
    pub async fn question_error(&self, context: &MessageContext, error: &question::Error) {
        let (key, failure_log) = match ErrorReply::of(error) {
            ErrorReply::ThreadBinding { sqlstate } => {
                self.metrics()
                    .observe_session_thread_binding_failure(ThreadBindingCode::classify(sqlstate));
                tracing::warn!(error = error as &(dyn std::error::Error + 'static), room = %context.room_id, user_id = %log_ref(&context.user_id), sqlstate, "question_thread_binding_permanent_failure");
                self.send_message(
                    context,
                    GENERATION_FAILED_KEY,
                    "send_thread_binding_failure_message_failed",
                )
                .await;
                return Attribution::report(Outcome::Permanent);
            }
            ErrorReply::Notice { key, failure_log } => (key, failure_log),
            ErrorReply::Unreported => return Attribution::report(Outcome::Failed),
        };
        let sent = self.send_message(context, key, failure_log).await;
        Attribution::report(sent_outcome(sent));
    }
}

impl<P: Ports> answer::Runtime for Handle<P> {
    type OutboxError = question::Error;

    async fn begin_generation(
        &self,
        context: &MessageContext,
        deadline: tokio::time::Instant,
    ) -> bool {
        let started = context
            .begin_effect(CommandEffect::Generation, Some(deadline))
            .await;
        if started {
            Attribution::side_effect_started();
        } else {
            Attribution::report(Outcome::Failed);
        }
        started
    }

    async fn begin_delivery(&self, context: &MessageContext) -> bool {
        context
            .begin_effect(CommandEffect::Answer, Some(self.questions.write_deadline()))
            .await
    }

    async fn load_reply(
        &self,
        context: &MessageContext,
    ) -> Result<Option<StoredReply>, question::Error> {
        self.questions.load_reply(context).await
    }

    async fn stage_reply(
        &self,
        context: &MessageContext,
        staging: Staging,
    ) -> Result<StoredReply, question::Error> {
        let rich_text = staging.content != Content::Notice && context.is_open_chat();
        let draft = Draft {
            rich_text,
            reply_text: staging.reply_text,
            content: staging.content,
        };
        let stored = if let Some((deadline, receipt)) =
            Attribution::defer_notice(self.questions.write_deadline())
        {
            let questions = self.questions.clone();
            let context = context.clone();
            let stage = Attribution::stage();
            let on_write = move || {
                if let Some(stage) = stage {
                    stage.mark_reply_stage();
                }
            };
            let write = self.settlements.spawn(async move {
                let result = questions
                    .stage_reply_until(&context, draft, deadline, on_write)
                    .await;
                let staged = result.as_ref().is_ok_and(|stored| {
                    !canceled_with_session(stored)
                        && stored.reply.matches_claim(&context)
                        && stored.reply.content.answer().is_some()
                });
                let _ = receipt.send(if staged {
                    Outcome::Success
                } else {
                    Outcome::Unknown
                });
                result
            });
            match write.await {
                Ok(result) => result?,
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Err(error) => {
                    return Err(question::Error::Usage(usage::Error::Publication(Box::new(
                        error,
                    ))));
                }
            }
        } else {
            self.questions
                .stage_reply(context, draft, Attribution::reply_stage_started)
                .await?
        };
        if canceled_with_session(&stored) {
            return Err(question::Error::Usage(usage::Error::SessionDeleted));
        }
        Ok(stored)
    }

    async fn mark_reply_delivered(&self, context: &MessageContext) -> bool {
        self.settle_question(context, QuestionSettlement::Delivered)
            .await
    }

    async fn clear_reply(&self, context: &MessageContext) -> bool {
        self.settle_question(context, QuestionSettlement::Cleared)
            .await
    }

    async fn send_answer(&self, context: &MessageContext, outgoing: Outgoing<'_>) -> Delivery {
        if !outgoing.reply.reply.matches_claim(context) {
            return Err(Unconfirmed::NotSent);
        }
        let options = staged::Outgoing {
            mention: outgoing.mention,
            latency: outgoing.latency,
        };
        let partial = self.artifact_mention(context, &outgoing).await;
        let attempt = partial.then(ReplyAttempt::start);
        let result = self
            .replies
            .deliver_staged(context, &outgoing.reply.reply, options)
            .await;
        if let Some(issued) = attempt {
            issued.disarm();
        }
        match result {
            Err(Unconfirmed::NotSent) if partial => Err(Unconfirmed::Unknown),
            other => other,
        }
    }

    async fn outbox_failure(&self, context: &MessageContext, error: &question::Error) {
        self.replies.question_error(context, error).await;
    }

    async fn report_usage_failure(&self, _context: &MessageContext) {
        Attribution::report(Outcome::Failed);
    }

    async fn report_unconfirmed(&self, context: &MessageContext, failure: Unconfirmed) {
        let outcome = match failure {
            Unconfirmed::NotSent => context.not_sent(CommandEffect::Answer).await,
            Unconfirmed::Permanent => Outcome::Permanent,
            Unconfirmed::Unknown => Outcome::Unknown,
            Unconfirmed::Conflict => {
                let blocked = self
                    .settle_question(context, QuestionSettlement::Blocked)
                    .await;
                if blocked {
                    Outcome::Permanent
                } else {
                    Outcome::Unknown
                }
            }
        };
        Attribution::report(outcome);
    }

    async fn mention_answer(&self, context: &MessageContext, answer: String) -> String {
        let nickname = canonical_nickname(&self.lookup, context).await;
        prepare_mentioned_answer(context, &nickname, &answer)
    }
}
