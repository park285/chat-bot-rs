use std::time::Duration;

use chatbot_features::promptcomposer::ComposeError;
use chatbot_features::types::ReplyPolicy;
use chatbot_observability::Event;
use chatbot_platform::digest::log_ref;
use tokio::time::{Instant, timeout_at};

use super::Inquiry;
use crate::answer::engine::{ComposeFailure, LoadError};
use crate::answer::failure::GenerationFailure;
use crate::answer::memory::Memory;
use crate::answer::{Controller, Runtime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Notice {
    key: &'static str,
    failure_log: &'static str,
}

const TEMPLATE_FAILED: Notice = Notice {
    key: "bot.errors.template_failed",
    failure_log: "send_template_failure_message_failed",
};
const ANSWER_BLOCKED: Notice = Notice {
    key: "bot.errors.answer_blocked",
    failure_log: "send_answer_blocked_message_failed",
};

impl<R: Runtime, M: Memory> Controller<R, M> {
    async fn notify(&self, inquiry: &Inquiry<'_>, notice: Notice) -> bool {
        let context = inquiry.question.context;
        let text = self
            .parts
            .messages
            .get_in(&context.room_id, notice.key, &[]);
        let policy = ReplyPolicy::new(notice.failure_log);
        timeout_at(
            inquiry.deadline,
            self.runtime.send_reply_with_policy(context, &text, policy),
        )
        .await
        .unwrap_or(false)
    }

    pub(super) async fn compose_failed(&self, inquiry: &Inquiry<'_>, failure: ComposeFailure) {
        let context = inquiry.question.context;
        match failure {
            ComposeFailure::SessionLoad(error) => self.session_load_failed(inquiry, &error).await,
            ComposeFailure::Compose(ComposeError::Guard(error)) => {
                self.runtime.guard_failure(context, &error).await;
            }
            ComposeFailure::Compose(error) => {
                self.parts.metrics.count(Event::BotTemplateFailure);
                tracing::error!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "prompt_build_failed"
                );
                self.notify(inquiry, TEMPLATE_FAILED).await;
            }
        }
    }

    async fn session_load_failed(&self, inquiry: &Inquiry<'_>, error: &LoadError) {
        let context = inquiry.question.context;
        tracing::warn!(
            room = %context.room_id,
            user_id = %log_ref(&context.user_id),
            error = error as &(dyn std::error::Error + 'static),
            "answer_session_load_failed"
        );
        self.runtime.report_usage_failure(context).await;
    }

    pub(super) async fn answer_blocked(
        &self,
        inquiry: &Inquiry<'_>,
        error: &(dyn std::error::Error + Sync + 'static),
    ) {
        self.parts.metrics.count(Event::BotSafetyBlocked);
        tracing::warn!(
            error = error as &(dyn std::error::Error + 'static),
            room = %inquiry.question.context.room_id,
            "answer_output_blocked"
        );
        self.notify(inquiry, ANSWER_BLOCKED).await;
    }

    pub(super) async fn generation_failed(
        &self,
        inquiry: &Inquiry<'_>,
        timeout: Duration,
        failure: &GenerationFailure,
    ) {
        let question = inquiry.question;
        let context = question.context;
        if matches!(failure,GenerationFailure::Provider(error) if error.rejected()) {
            context.record_generation_rejection().await;
        }
        let reason = failure.reason();
        self.parts.metrics.count(Event::BotGenerationFailure);
        self.parts.metrics.observe_llm_generation_failure(reason);
        let now = Instant::now();
        tracing::error!(
            error = failure as &(dyn std::error::Error + 'static),
            room = %context.room_id,
            thread_id = %context.thread_id,
            session_thread_id = %context.session_thread_key().unwrap_or_default(),
            user_id = %log_ref(&context.user_id),
            failure_class = reason.into_str(),
            generation_timeout = ?timeout,
            question_length = question.prompt.trim().chars().count(),
            request_timeout_remaining = ?inquiry.deadline.saturating_duration_since(now),
            request_deadline_passed = now >= inquiry.deadline,
            "generation_failed"
        );
        let notice = Notice {
            key: failure.message_key(question.prompt),
            failure_log: "send_failure_message_failed",
        };
        self.notify(inquiry, notice).await;
    }
}
