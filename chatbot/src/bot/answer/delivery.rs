use tokio::time::Instant;

use super::deliverylatency::Tracker;
use super::finalize::{Finalizer, Target, Turn, stored_usage};
use super::memory::Memory;
use super::{Controller, Outgoing, Question, Runtime};
use crate::bot::irisreply::{DeliveryOutcome, QUESTION_REPLY};
use crate::bot::parse::CommandKind;
use crate::bot::persona::PersonaId;
use crate::bot::types::MessageContext;
use crate::bot::usage::{ReplyState, StoredReply};
use crate::platform::digest::log_ref;
use crate::platform::observability::answermetrics::DeliveryPhase;

pub const fn should_mention(kind: CommandKind, answer: bool) -> bool {
    answer && matches!(kind, CommandKind::Ask | CommandKind::AskImage)
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    #[tracing::instrument(skip_all, fields(question_ref = %log_ref(stored.reply.canonical_message_id.trim())))]
    pub async fn resume(&self, question: Question<'_>, stored: &StoredReply) {
        self.deliver(question, stored, None).await;
    }

    pub async fn finalize(&self, context: &MessageContext, turn: Turn<'_>) -> bool {
        self.finalizer()
            .finalize(Target::of_context(context), turn)
            .await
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
            reply_state = stored.state.as_str(),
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
            ReplyState::Finalized | ReplyState::Canceled => {
                self.cleanup(question.context, stored).await;
                false
            }
            ReplyState::Blocked => {
                self.runtime
                    .report_delivery_conflict(question.context)
                    .await;
                false
            }
            ReplyState::Staged => {
                self.confirm(question, stored, latency).await && self.mark(question, latency).await
            }
            ReplyState::Delivered => {
                stage!(info, question.context, question.kind, "reply_resumed");
                true
            }
        }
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
        self.cleanup(context, stored).await;
    }

    async fn confirm(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
        latency: Option<&Tracker>,
    ) -> bool {
        let context = question.context;
        let answer = stored.reply.content.answer();
        let mention = should_mention(question.kind, answer.is_some());
        if mention && answer.is_some_and(|answer| answer.artifact.is_some()) {
            self.runtime.send_mention(context).await;
        }
        let outgoing = Outgoing {
            reply: stored,
            mention,
            latency,
        };
        let outcome = QUESTION_REPLY
            .scope((), self.runtime.send_answer(context, outgoing))
            .await;
        match outcome {
            Some(outcome @ (DeliveryOutcome::Fresh | DeliveryOutcome::Duplicate)) => {
                stage!(
                    info,
                    context,
                    question.kind,
                    "iris_confirmed",
                    delivery_outcome = outcome.as_str()
                );
                true
            }
            Some(DeliveryOutcome::Conflict) => {
                self.runtime.report_delivery_conflict(context).await;
                false
            }
            None => {
                self.runtime.report_usage_failure(context).await;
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
            self.runtime.report_usage_failure(context).await;
        }
        marked
    }

    async fn finalize_reply(&self, question: Question<'_>, stored: &StoredReply) -> bool {
        let context = question.context;
        let Some(answer) = stored.reply.content.answer() else {
            return true;
        };
        let persona = if answer.persona.is_empty() {
            PersonaId::from_stored(context.persona_id.as_deref().unwrap_or_default())
                .unwrap_or_default()
                .config_key()
        } else {
            PersonaId::from_config_key(&answer.persona)
                .unwrap_or_default()
                .config_key()
        };
        let turn = Turn {
            prompt: question.prompt,
            answer: &answer.storage_text,
            usage: stored_usage(answer.tokens),
            model: &answer.model,
            persona: Some(persona),
        };
        let applied = self
            .finalizer()
            .finalize(Target::of_reply(stored), turn)
            .await;
        if applied {
            stage!(info, context, question.kind, "session_applied");
        }
        applied
    }

    async fn cleanup(&self, context: &MessageContext, stored: &StoredReply) {
        if stored.reply.content.answer().is_none() {
            return;
        }
        if let Err(error) = self.finalizer().cleanup(stored).await {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "session_idempotency_cleanup_failed"
            );
            self.runtime.report_usage_failure(context).await;
        }
    }

    fn finalizer(&self) -> Finalizer<'_, M> {
        Finalizer {
            memory: &self.parts.memory,
            metrics: &self.parts.metrics,
            append_timeout: self.settings.append_timeout,
        }
    }
}
