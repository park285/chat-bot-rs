use chatbot_emoticon::parse::CommandKind;
use chatbot_features::irisreply::{QUESTION_REPLY, Unconfirmed};
use chatbot_guard::promptguard::Source;
use chatbot_observability::answermetrics::DeliveryPhase;
use chatbot_observability::deliverylatency::Tracker;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::{ReplyState, StoredReply};
use tokio::time::Instant;

use super::memory::Memory;
use super::{
    controller::Controller,
    runtime::{Outgoing, Question, Runtime},
};

pub const fn should_mention(kind: CommandKind, answer: bool) -> bool {
    answer && matches!(kind, CommandKind::Ask | CommandKind::AskImage)
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    #[tracing::instrument(skip_all, fields(question_ref = %log_ref(stored.reply.canonical_message_id.trim())))]
    pub async fn resume(&self, question: Question<'_>, stored: &StoredReply) {
        if stored.state == ReplyState::Staged
            && let Some(answer) = stored.reply.content.answer()
        {
            if (answer.image_prompt || question.kind == CommandKind::AskImage)
                && !self.guarded(question, Source::ImagePrompt, true).await
            {
                return;
            }
            if !self.guarded(question, Source::UserPrompt, true).await {
                return;
            }
        }
        self.deliver(question, stored, None).await;
    }

    pub(super) async fn deliver(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
        latency: Option<&Tracker>,
    ) {
        stage!(
            info,
            question.context,
            question.kind,
            "reply_ready",
            reply_state = stored.state.into_str(),
            billable_tokens = stored
                .reply
                .content
                .answer()
                .and_then(|answer| answer.tokens.billable())
        );
        if self.ready(question, stored, latency).await {
            self.complete(question, stored).await;
        }
    }

    async fn ready(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
        latency: Option<&Tracker>,
    ) -> bool {
        match stored.state {
            ReplyState::Finalized | ReplyState::Canceled => false,
            ReplyState::Blocked => {
                self.runtime
                    .report_unconfirmed(question.context, Unconfirmed::Conflict)
                    .await;
                false
            }
            ReplyState::Staged => self.send_staged(question, stored, latency).await,
            ReplyState::Delivered => {
                stage!(info, question.context, question.kind, "reply_resumed");
                true
            }
        }
    }

    async fn send_staged(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
        latency: Option<&Tracker>,
    ) -> bool {
        if !self.runtime.begin_delivery(question.context).await {
            self.runtime.report_usage_failure(question.context).await;
            return false;
        }
        self.confirm(question, stored, latency).await && self.mark(question, latency).await
    }

    async fn complete(&self, question: Question<'_>, stored: &StoredReply) {
        let context = question.context;
        if !self.finalize_reply(question, stored).await || !self.runtime.clear_reply(context).await
        {
            stage!(
                warn,
                context,
                question.kind,
                "reply_finalization_unconfirmed"
            );
            self.runtime.report_usage_failure(context).await;
            return;
        }
        stage!(info, context, question.kind, "reply_finalized");
    }

    async fn confirm(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
        latency: Option<&Tracker>,
    ) -> bool {
        let context = question.context;
        let outgoing = Outgoing {
            reply: stored,
            mention: should_mention(question.kind, stored.reply.content.answer().is_some()),
            latency,
        };
        let outcome = QUESTION_REPLY
            .scope((), self.runtime.send_answer(context, outgoing))
            .await;
        match outcome {
            Ok(outcome) => {
                stage!(
                    info,
                    context,
                    question.kind,
                    "iris_confirmed",
                    delivery_outcome = outcome.into_str()
                );
                true
            }
            Err(failure) => {
                tracing::warn!(
                    answer_ref = %log_ref(stored.reply.client_request_id.trim()),
                    answer_outcome = failure.into_str(),
                    "question_answer_unconfirmed"
                );
                self.runtime.report_unconfirmed(context, failure).await;
                false
            }
        }
    }

    async fn mark(&self, question: Question<'_>, latency: Option<&Tracker>) -> bool {
        let context = question.context;
        let started = Instant::now();
        let marked = self.runtime.mark_reply_delivered(context).await;
        if let Some(latency) = latency {
            latency.since(DeliveryPhase::OutboxMarkDelivered, started);
            if marked {
                latency.finish();
            }
        }
        if marked {
            stage!(info, context, question.kind, "reply_sent");
        } else {
            stage!(warn, context, question.kind, "delivery_record_unconfirmed");
            self.runtime
                .report_unconfirmed(context, Unconfirmed::Unknown)
                .await;
        }
        marked
    }
}
