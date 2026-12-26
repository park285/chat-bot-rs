use std::future::Future;
use std::time::Duration;

use chatbot_emoticon::parse::CommandKind;
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, InputImage, Message, TokenUsage, WebSearch,
};
use tokio::time::Instant;

use super::{Inquiry, Plan};
use crate::answer::cache::prompt_cache_key;
use crate::answer::engine::{Composed, Engine, Generated, Steps};
use crate::answer::failure::GenerationFailure;
use crate::answer::memory::Memory;
use crate::answer::progress::Notices;
use crate::answer::{Controller, Runtime};

const fn kind_label(kind: CommandKind) -> &'static str {
    if matches!(kind, CommandKind::AskImage) {
        "image"
    } else {
        "text"
    }
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    pub(super) fn generation_timeout(&self, kind: CommandKind) -> Duration {
        if kind == CommandKind::AskImage {
            return self.settings.vision_timeout;
        }
        if self.parts.grounder.is_some() {
            self.settings.generation_timeout + self.settings.grounding_timeout
        } else {
            self.settings.generation_timeout
        }
    }

    fn budget_failure(&self, inquiry: &Inquiry<'_>) -> Option<GenerationFailure> {
        let minimum = self.settings.image_vision_min_budget;
        if inquiry.question.kind != CommandKind::AskImage || minimum.is_zero() {
            return None;
        }
        let remaining = inquiry.deadline.saturating_duration_since(Instant::now());
        (remaining < minimum).then_some(GenerationFailure::Budget { remaining, minimum })
    }

    pub(super) async fn generate(
        &self,
        inquiry: &Inquiry<'_>,
        plan: Plan,
        composed: Composed,
    ) -> Option<Generated> {
        let question = inquiry.question;
        let timeout = self.generation_timeout(question.kind);
        let image_budget = (question.kind == CommandKind::AskImage)
            .then_some(self.settings.image_vision_min_budget);
        let remaining = inquiry.deadline.saturating_duration_since(Instant::now());
        if let Some(failure) = self.budget_failure(inquiry) {
            stage!(
                info, question.context, question.kind, "generation_skipped",
                generation_timeout = ?timeout,
                generation_kind = kind_label(question.kind),
                elapsed_before_generation = ?inquiry.started.elapsed(),
                error = &failure as &(dyn std::error::Error + 'static),
                min_image_vision_budget = ?image_budget,
                request_timeout_remaining_at_generation_start = ?remaining
            );
            self.generation_failed(inquiry, timeout, &failure).await;
            return None;
        }
        stage!(
            info, question.context, question.kind, "generation_started",
            generation_timeout = ?timeout,
            generation_kind = kind_label(question.kind),
            elapsed_before_generation = ?inquiry.started.elapsed(),
            min_image_vision_budget = ?image_budget,
            request_timeout_remaining_at_generation_start = ?remaining
        );
        let engine = Engine {
            controller: self,
            question,
            deadline: inquiry.deadline.min(Instant::now() + timeout),
        };
        let started = Instant::now();
        let generated = self
            .with_progress(inquiry, engine.run(plan, composed))
            .await;
        self.settle_generation(inquiry, started, generated).await
    }

    async fn with_progress<F: Future>(&self, inquiry: &Inquiry<'_>, work: F) -> F::Output {
        let notices = Notices {
            replier: &self.runtime,
            context: inquiry.question.context,
            messages: &self.parts.messages,
            metrics: &self.parts.metrics,
            first: self.settings.first_notice_delay,
            second: self.settings.second_notice_delay,
            deadline: inquiry.deadline,
        };
        notices.around(work).await
    }

    async fn settle_generation(
        &self,
        inquiry: &Inquiry<'_>,
        started: Instant,
        generated: Result<Generated, GenerationFailure>,
    ) -> Option<Generated> {
        let calls = generated
            .as_ref()
            .map_or_else(GenerationFailure::partial_web_search_calls, |generated| {
                generated.answer.web_search_calls
            });
        self.parts
            .metrics
            .observe_web_search_calls(u64::try_from(calls).unwrap_or_default());
        match generated {
            Ok(generated) => {
                self.generation_succeeded(inquiry, started, &generated.answer);
                Some(generated)
            }
            Err(GenerationFailure::NotStarted) => None,
            Err(failure @ GenerationFailure::Unprotected(_))
                if !matches!(
                    failure,
                    GenerationFailure::Unprotected(
                        chatbot_session::prompt::ProtectionError::Canceled
                    )
                ) =>
            {
                self.answer_blocked(inquiry, &failure).await;
                None
            }
            Err(failure) => {
                self.unsettled(inquiry, started, &failure).await;
                None
            }
        }
    }

    async fn unsettled(
        &self,
        inquiry: &Inquiry<'_>,
        started: Instant,
        failure: &GenerationFailure,
    ) {
        let question = inquiry.question;
        if failure.restricted() {
            stage!(
                info, question.context, question.kind, "generation_blocked",
                elapsed = ?started.elapsed(),
                error = failure as &(dyn std::error::Error + 'static)
            );
            self.answer_blocked(inquiry, failure).await;
            return;
        }
        let usage = failure.partial_usage();
        stage!(
            info, question.context, question.kind, "generation_failed",
            elapsed = ?started.elapsed(),
            error = failure as &(dyn std::error::Error + 'static),
            input_tokens = usage.input,
            tool_use_input_tokens = usage.tool_use_input,
            reasoning_tokens = usage.reasoning_output,
            output_tokens = usage.output
        );
        let timeout = self.generation_timeout(question.kind);
        self.generation_failed(inquiry, timeout, failure).await;
    }

    fn generation_succeeded(
        &self,
        inquiry: &Inquiry<'_>,
        started: Instant,
        answer: &CompletionResult,
    ) {
        let question = inquiry.question;
        let elapsed = started.elapsed();
        let usage: TokenUsage = answer.usage;
        stage!(
            info, question.context, question.kind, "generation_succeeded",
            elapsed = ?elapsed,
            answer_length = answer.text.trim().chars().count(),
            input_tokens = usage.input,
            tool_use_input_tokens = usage.tool_use_input,
            reasoning_tokens = usage.reasoning_output,
            output_tokens = usage.output,
            service_tier = (!answer.billing.service_tier.is_empty()).then_some(answer.billing.service_tier.as_str())
        );
        self.parts.metrics.observe_llm_generation(elapsed, &usage);
    }
}

impl<R: Runtime, M: Memory> Engine<'_, R, M> {
    pub async fn run(
        &self,
        plan: Plan,
        composed: Composed,
    ) -> Result<Generated, GenerationFailure> {
        let protection = self.protect(&composed.messages).await?;
        match plan {
            Plan::Text => self.ask(composed, protection).await,
            Plan::Image(images) => self.image(composed, images, protection).await,
        }
    }

    fn request(&self, messages: Vec<Message>, model: &str) -> CompletionRequest {
        CompletionRequest {
            messages,
            cache_key: chatbot_provider::ai::specified(prompt_cache_key(self.question.context)),
            model: chatbot_provider::ai::specified(model),
            response_format: Some(self.controller.response_format.clone()),
            ..CompletionRequest::default()
        }
    }

    async fn ask(
        &self,
        composed: Composed,
        protection: std::sync::Arc<chatbot_session::prompt::GenerationProtection>,
    ) -> Result<Generated, GenerationFailure> {
        let settings = &self.controller.settings;
        let mut request = self.request(composed.messages, &settings.chat_model);
        if settings.native_web_search {
            request.web_search = WebSearch::Allowed;
            request.disable_retries = true;
        }
        if self.controller.parts.grounder.is_some() {
            self.begin_generation().await?;
        }
        let grounded = self.ground().await;
        let reusable = grounded.context_messages.is_empty().then_some(protection);
        grounded.apply_to(&mut request);
        let steps = Steps {
            revision: composed.revision,
            correct_promise: true,
            fill_input_tokens: true,
        };
        let mut generated = self
            .complete_question(
                &mut request,
                grounded.context_messages.clone(),
                steps,
                reusable,
            )
            .await
            .map_err(|mut failure| {
                if let GenerationFailure::Provider(error) = &mut failure
                    && grounded.status.is_some()
                {
                    grounded.overlay(&mut error.result);
                    error.mark_prior_work();
                }
                failure
            })?;
        grounded.overlay(&mut generated.answer);
        Ok(generated)
    }

    async fn image(
        &self,
        composed: Composed,
        images: Vec<InputImage>,
        protection: std::sync::Arc<chatbot_session::prompt::GenerationProtection>,
    ) -> Result<Generated, GenerationFailure> {
        let settings = &self.controller.settings;
        let model = settings
            .image_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&settings.chat_model);
        let mut request = self.request(composed.messages, model);
        request.input_images = images;
        self.complete_question(
            &mut request,
            Vec::new(),
            Steps {
                revision: composed.revision,
                ..Steps::default()
            },
            Some(protection),
        )
        .await
    }
}
