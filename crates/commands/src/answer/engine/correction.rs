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
mod tests {
    use std::time::Duration;

    use chatbot_emoticon::parse::CommandKind;
    use tokio::time::Instant;

    use super::*;
    use crate::answer::Question;
    use crate::answer::tests::support::{
        Build, FakeGenerator, QUESTION, answer, context, metric_line,
    };

    fn is_promise(raw: &str) -> bool {
        inspect_output(raw, Some(MAX_PROMISE_SCAN_BYTES)).is_promise
    }

    #[test]
    fn promise_detector_is_narrow() {
        for value in [
            "찾아볼게요.",
            "먼저 찾아보겠습니다.",
            "검색해보겠습니다",
            "관련 출처를 먼저 확인하겠습니다.",
            "I'll look it up.",
            r#"{"answer_body":"검색해볼게요.","sources":[]}"#,
        ] {
            assert!(is_promise(value), "{value}");
        }
        for value in [
            "오늘 서울 기온은 18도입니다.",
            "현재 확인 가능한 내용은 A입니다. 추가 검증이 필요합니다.",
            "답은 4입니다. 필요하면 관련 출처를 찾아볼게요.",
            "'찾아볼게요'는 영어로 'I'll look it up'입니다.",
            "관련 출처를 먼저 확인하겠습니다라는 문장을 더 자연스럽게 고쳐 주세요.",
            r#"{"answer_body":"현재 답은 A입니다.","sources":[]}"#,
            r#"{"answer_body":"검색해볼게요.","answer_body":"A입니다."}"#,
            r#"{"answer_body":null}"#,
        ] {
            assert!(!is_promise(value), "{value}");
        }
    }

    #[test]
    fn promise_detector_bounds_its_scan() {
        for (padding, promise) in [
            (MAX_PROMISE_SCAN_BYTES, "찾아볼게요."),
            (65 * 1024, "먼저 찾아보겠습니다."),
        ] {
            assert!(!is_promise(&format!("{}{promise}", " ".repeat(padding))));
        }
        let huge = format!(
            "{{\"answer_body\":\"{}\"}}",
            "가".repeat(4 * MAX_PROMISE_SCAN_BYTES)
        );
        let started = std::time::Instant::now();
        assert!(!is_promise(&huge));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    fn request() -> CompletionRequest {
        CompletionRequest {
            messages: vec![
                Message::new(Role::System, "system prompt"),
                Message::new(Role::User, QUESTION),
            ],
            ..CompletionRequest::default()
        }
    }

    #[tokio::test]
    async fn protect_and_validate_answer_reject_expired_deadlines() {
        let harness = Build::default().harness();
        let meta = context();
        let expired = Instant::now() - Duration::from_secs(1);
        let engine = Engine {
            controller: &harness.controller,
            question: Question {
                context: &meta,
                kind: CommandKind::Ask,
                prompt: QUESTION,
            },
            deadline: expired,
        };
        let req = request();
        assert!(matches!(
            engine.protect(&req.messages).await,
            Err(GenerationFailure::Deadline)
        ));
        let protection = guarded::protect(&req.messages).await.expect("protection");
        assert!(matches!(
            engine
                .validate_answer(
                    &protection,
                    AnswerValidation {
                        text: "완결된 답변입니다.".to_owned(),
                        answer_body: None,
                        artifact_content: None,
                        is_promise: false,
                    }
                )
                .await,
            Err(GenerationFailure::Deadline)
        ));
    }

    #[tokio::test]
    async fn correct_promise_only_records_unavailable_when_protection_deadline_is_expired() {
        let harness = Build {
            generator: FakeGenerator::answering(vec![Ok(answer("완결된 답변입니다."))]),
            ..Build::default()
        }
        .harness();
        let meta = context();
        let engine = Engine {
            controller: &harness.controller,
            question: Question {
                context: &meta,
                kind: CommandKind::Ask,
                prompt: QUESTION,
            },
            deadline: Instant::now() - Duration::from_secs(1),
        };
        let result = engine
            .correct_promise_only(&request(), answer("찾아볼게요."))
            .await;
        assert!(matches!(result, Err(GenerationFailure::Deadline)));
        assert_eq!(harness.generator.requests().len(), 0);
        assert!(
            metric_line(
                &harness.metrics,
                "chat_bot_answer_promise_correction_terminal_total{status=\"unavailable\"}"
            )
            .is_some_and(|line| line.ends_with(" 1"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn correct_promise_only_records_unavailable_when_validation_deadline_expires() {
        let mut generator = FakeGenerator::answering(vec![Ok(answer("완결된 답변입니다."))]);
        generator.delay = Duration::from_secs(1);
        let harness = Build {
            generator,
            ..Build::default()
        }
        .harness();
        let meta = context();
        let engine = Engine {
            controller: &harness.controller,
            question: Question {
                context: &meta,
                kind: CommandKind::Ask,
                prompt: QUESTION,
            },
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let result = engine
            .correct_promise_only(&request(), answer("찾아볼게요."))
            .await;
        assert!(matches!(result, Err(GenerationFailure::Deadline)));
        assert_eq!(harness.generator.requests().len(), 1);
        assert!(
            metric_line(
                &harness.metrics,
                "chat_bot_answer_promise_correction_terminal_total{status=\"unavailable\"}"
            )
            .is_some_and(|line| line.ends_with(" 1"))
        );
    }
}
