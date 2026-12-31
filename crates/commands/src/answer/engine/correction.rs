use std::sync::Arc;

use chatbot_features::response::{self, AssistantResponse};
use chatbot_observability::answermetrics::{PromiseCorrectionObservation, PromiseCorrectionStatus};
use chatbot_provider::ai::{CompletionRequest, CompletionResult, Message, Role, WebSearch};
use chatbot_session::prompt::{GenerationProtection, ProtectionError};
use tokio::time::{Instant, timeout_at};

use super::Engine;
use crate::answer::Runtime;
use crate::answer::context::insert_context;
use crate::answer::failure::GenerationFailure;
use crate::answer::guarded;
use crate::answer::memory::Memory;
use crate::answer::promise::{
    CORRECTION_INSTRUCTION, MAX_PROMISE_SCAN_BYTES, is_promise_body, validate_parts,
};

pub type ParsedResult = Option<Result<AssistantResponse, response::Error>>;

pub type Corrected = (
    CompletionResult,
    ParsedResult,
    Option<Arc<GenerationProtection>>,
);

struct InspectedOutput {
    is_promise: bool,
    answer_body: Option<String>,
    artifact_content: Option<String>,
    parsed: ParsedResult,
}

struct AnswerValidation {
    text: String,
    answer_body: Option<String>,
    artifact_content: Option<String>,
    is_promise: bool,
}

fn inspect_output(raw: &str, max_scan_bytes: Option<usize>) -> InspectedOutput {
    let within_scan = max_scan_bytes.is_none_or(|limit| raw.len() <= limit);
    if !within_scan || !raw.trim().starts_with('{') {
        return InspectedOutput {
            is_promise: within_scan && is_promise_body(raw, None),
            answer_body: None,
            artifact_content: None,
            parsed: None,
        };
    }
    let inspected = response::inspect(raw);
    let is_promise = is_promise_body(raw, inspected.answer_body.as_deref());
    InspectedOutput {
        is_promise,
        answer_body: inspected.answer_body,
        artifact_content: inspected.artifact_content,
        parsed: Some(inspected.response),
    }
}

impl<R: Runtime, M: Memory> Engine<'_, R, M> {
    async fn validate_answer(
        &self,
        protection: &Arc<GenerationProtection>,
        validation: AnswerValidation,
    ) -> Result<(), GenerationFailure> {
        if Instant::now() >= self.deadline {
            return Err(GenerationFailure::Deadline);
        }
        let AnswerValidation {
            text,
            answer_body,
            artifact_content,
            is_promise,
        } = validation;
        timeout_at(
            self.deadline,
            guarded::check(protection, move |protection| {
                validate_parts(
                    protection,
                    &text,
                    answer_body.as_deref(),
                    artifact_content.as_deref(),
                )
            }),
        )
        .await
        .map_err(|_| GenerationFailure::Deadline)?
        .map_err(|_| GenerationFailure::Protection(ProtectionError::Canceled))?
        .map_err(GenerationFailure::Restricted)?;
        if is_promise {
            return Err(GenerationFailure::PromiseOnly);
        }
        Ok(())
    }

    async fn protect_correction(
        &self,
        messages: &[Message],
    ) -> Result<Arc<GenerationProtection>, GenerationFailure> {
        let protected = if Instant::now() >= self.deadline {
            Err(GenerationFailure::Deadline)
        } else {
            timeout_at(self.deadline, guarded::protect(messages))
                .await
                .map_err(|_| GenerationFailure::Deadline)
                .and_then(|protected| protected.map_err(GenerationFailure::Protection))
        };
        if protected.is_err() {
            self.observe_correction(PromiseCorrectionStatus::Unavailable, None);
        }
        protected
    }

    pub(super) async fn correct_promise_only(
        &self,
        request: &CompletionRequest,
        answer: CompletionResult,
    ) -> Result<Corrected, GenerationFailure> {
        let initial = inspect_output(&answer.text, Some(MAX_PROMISE_SCAN_BYTES));
        if !initial.is_promise {
            return Ok((answer, initial.parsed, None));
        }
        if request.web_search.allowed() || !request.videos.is_empty() {
            self.observe_correction(PromiseCorrectionStatus::Unavailable, None);
            return Err(GenerationFailure::PromiseOnly);
        }
        let corrected_request = correction_request(request);
        let protection = self.protect_correction(&corrected_request.messages).await?;
        let started = Instant::now();
        let generated = self.generate(&corrected_request).await;
        let duration = started.elapsed();
        let mut corrected = generated.map_err(|mut failure| {
            self.observe_correction(PromiseCorrectionStatus::CallError, Some(duration));
            if let GenerationFailure::Provider(error) = &mut failure {
                error.mark_prior_work();
                error.result.usage = answer.usage.with_total() + error.result.usage.with_total();
                error.result.usage_reported &= answer.usage_reported;
            }
            failure
        })?;
        let inspected = inspect_output(&corrected.text, None);
        let checked = self
            .validate_answer(
                &protection,
                AnswerValidation {
                    text: corrected.text.clone(),
                    answer_body: inspected.answer_body,
                    artifact_content: inspected.artifact_content,
                    is_promise: inspected.is_promise,
                },
            )
            .await;
        let status = correction_status(&checked);
        self.observe_correction(status, Some(duration));
        checked?;
        self.fill_missing_input_tokens(&corrected_request, &mut corrected)
            .await;
        corrected.usage = answer.usage.with_total() + corrected.usage.with_total();
        corrected.usage_reported &= answer.usage_reported;
        corrected.usage_fields.original_input = chatbot_provider::ai::InputAccounting::Included;
        corrected.usage_fields.total_derived |= answer.usage_fields.total_derived;
        Ok((corrected, inspected.parsed, Some(protection)))
    }

    fn observe_correction(
        &self,
        status: PromiseCorrectionStatus,
        called: Option<std::time::Duration>,
    ) {
        self.controller
            .parts
            .metrics
            .observe_promise_correction(&PromiseCorrectionObservation {
                status,
                called: called.is_some(),
                duration: called.unwrap_or_default(),
            });
    }
}

fn correction_request(request: &CompletionRequest) -> CompletionRequest {
    let mut corrected_request = request.clone();
    insert_context(
        &mut corrected_request.messages,
        &[Message::new(Role::Developer, CORRECTION_INSTRUCTION)],
    );
    corrected_request.web_search = WebSearch::Disabled;
    corrected_request
}

const fn correction_status(checked: &Result<(), GenerationFailure>) -> PromiseCorrectionStatus {
    match checked {
        Ok(()) => PromiseCorrectionStatus::Success,
        Err(GenerationFailure::Restricted(_)) => PromiseCorrectionStatus::Restricted,
        Err(
            GenerationFailure::Deadline | GenerationFailure::Protection(ProtectionError::Canceled),
        ) => PromiseCorrectionStatus::Unavailable,
        Err(_) => PromiseCorrectionStatus::StillPromise,
    }
}

#[cfg(test)]
mod tests;
