use chatbot_observability::llmmetrics::{InputTokenPreflight, InputTokenPreflightOutcome};
use chatbot_provider::ai::Message;
use chatbot_provider::ai::{CompletionRequest, CompletionResult, InputTokenCounter};
use chatbot_session::{PreGeneration, SessionRevision};
use tokio::time::{Instant, timeout_at};

use super::Engine;
use crate::answer::Runtime;
use crate::answer::context::insert_context;
use crate::answer::failure::{CountError, GenerationFailure};
use crate::answer::memory::Memory;

pub const MAX_PRE_GENERATION_COMPACTION_PASSES: usize = 3;
const PREFLIGHT_STEP: &str = "count input tokens before generation";
const UNCONVERGED_STEP: &str = "count input tokens after pre-generation compaction";

enum Preflight {
    Ready(Option<i64>),
    Recompose,
}

impl<R: Runtime, M: Memory> Engine<'_, R, M> {
    pub fn counter(&self) -> Option<&dyn InputTokenCounter> {
        self.controller.parts.generator.input_token_counter()
    }

    pub async fn count(
        &self,
        counter: &dyn InputTokenCounter,
        request: &CompletionRequest,
    ) -> Result<i64, CountError> {
        let tokens = timeout_at(
            self.deadline,
            counter.count_input_tokens(request, self.deadline),
        )
        .await
        .map_err(|_| CountError::Deadline)?
        .map_err(CountError::Provider)?;
        Ok(i64::try_from(tokens).unwrap_or(i64::MAX))
    }

    pub(super) async fn prepare_messages(
        &self,
        request: &mut CompletionRequest,
        pinned: &[Message],
        revision: &mut SessionRevision,
    ) -> Result<(Option<i64>, bool), GenerationFailure> {
        let mut recomposed_any = false;
        for _ in 0..MAX_PRE_GENERATION_COMPACTION_PASSES {
            if let Preflight::Ready(tokens) = self.compact_if_needed(request, *revision).await? {
                return Ok((tokens, recomposed_any));
            }
            let mut recomposed = self.compose().await?;
            insert_context(&mut recomposed.messages, pinned);
            *revision = recomposed.revision;
            request.messages = recomposed.messages;
            recomposed_any = true;
        }
        self.admit_unconverged(request)
            .await
            .map(|tokens| (Some(tokens), recomposed_any))
    }

    async fn admit_unconverged(
        &self,
        request: &CompletionRequest,
    ) -> Result<i64, GenerationFailure> {
        let limit = self
            .controller
            .parts
            .memory
            .admission_limit(request.model.as_deref().unwrap_or_default());
        let counter = self
            .counter()
            .filter(|_| !request.videos.is_empty() && limit > 0);
        let Some(counter) = counter else {
            return Err(GenerationFailure::NotConverged);
        };
        let started = Instant::now();
        let tokens = match self.count(counter, request).await {
            Ok(tokens) => tokens,
            Err(error) => {
                self.observe_count_failure(&error);
                self.log_count_outcome("input_tokens_unconverged_count_failed", started, &error);
                return Err(GenerationFailure::Count {
                    step: UNCONVERGED_STEP,
                    error,
                });
            }
        };
        self.controller
            .parts
            .metrics
            .observe_input_token_preflight(InputTokenPreflight::COUNTED);
        if tokens >= limit {
            return Err(GenerationFailure::NotConverged);
        }
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "pre_generation_compaction_unconverged_video_admitted",
            input_tokens = tokens,
            admission_limit = limit
        );
        Ok(tokens)
    }

    async fn compact_if_needed(
        &self,
        request: &mut CompletionRequest,
        revision: SessionRevision,
    ) -> Result<Preflight, GenerationFailure> {
        let Some(counter) = self.counter() else {
            return Ok(Preflight::Ready(None));
        };
        let started = Instant::now();
        let tokens = match self.count(counter, request).await {
            Ok(tokens) => tokens,
            Err(error) => return self.preflight_failed(error, started, !request.videos.is_empty()),
        };
        self.controller
            .parts
            .metrics
            .observe_input_token_preflight(InputTokenPreflight::COUNTED);
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "input_tokens_preflight_counted",
            elapsed = ?started.elapsed(),
            input_tokens = tokens
        );
        let tokens = self.fit_video_frames(counter, request, tokens).await?;
        if self.compact(request, tokens, revision).await? {
            Ok(Preflight::Recompose)
        } else {
            Ok(Preflight::Ready(Some(tokens)))
        }
    }

    async fn compact(
        &self,
        request: &CompletionRequest,
        tokens: i64,
        revision: SessionRevision,
    ) -> Result<bool, GenerationFailure> {
        let started = Instant::now();
        let pre_generation = PreGeneration {
            revision: Some(revision),
            session_id: &self.question.context.active_session_id,
            model: request.model.as_deref().unwrap_or_default(),
            input_tokens: tokens,
            require_budget: !request.videos.is_empty(),
        };
        let compacted = timeout_at(
            self.deadline,
            self.controller.parts.memory.compact(pre_generation),
        )
        .await
        .map_err(|_| GenerationFailure::Deadline)
        .and_then(|result| result.map_err(GenerationFailure::Compaction));
        let compacted = match compacted {
            Ok(compacted) => compacted,
            Err(error) => {
                stage!(
                    info,
                    self.question.context,
                    self.question.kind,
                    "pre_generation_compaction_failed",
                    elapsed = ?started.elapsed(),
                    input_tokens = tokens,
                    error = &error as &(dyn std::error::Error + 'static)
                );
                return Err(error);
            }
        };
        if !compacted {
            return Ok(false);
        }
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "pre_generation_compacted",
            elapsed = ?started.elapsed(),
            input_tokens = tokens
        );
        Ok(true)
    }

    fn preflight_failed(
        &self,
        error: CountError,
        started: Instant,
        require_count: bool,
    ) -> Result<Preflight, GenerationFailure> {
        self.observe_count_failure(&error);
        if !require_count && error.unsupported() {
            self.log_count_outcome("input_tokens_preflight_skipped", started, &error);
            return Ok(Preflight::Ready(None));
        }
        self.log_count_outcome("input_tokens_preflight_failed", started, &error);
        Err(GenerationFailure::Count {
            step: PREFLIGHT_STEP,
            error,
        })
    }

    fn observe_count_failure(&self, error: &CountError) {
        let outcome = if error.unsupported() {
            InputTokenPreflightOutcome::Skipped
        } else {
            InputTokenPreflightOutcome::Failed
        };
        if let Some(preflight) = InputTokenPreflight::new(outcome, error.reason()) {
            self.controller
                .parts
                .metrics
                .observe_input_token_preflight(preflight);
        }
    }

    pub fn log_count_outcome(&self, stage: &'static str, started: Instant, error: &CountError) {
        let reason = error.reason().into_str();
        stage!(
            info,
            self.question.context,
            self.question.kind,
            stage,
            elapsed = ?started.elapsed(),
            reason,
            %error
        );
        tracing::warn!(reason, error = error.as_error(), "{stage}");
    }

    pub(super) async fn fill_missing_input_tokens(
        &self,
        request: &CompletionRequest,
        answer: &mut CompletionResult,
    ) {
        if !answer.needs_input_count() {
            return;
        }
        let Some(counter) = self.counter() else {
            return;
        };
        let started = Instant::now();
        match self.count(counter, request).await {
            Ok(tokens) => {
                answer.apply_input_count(tokens);
                stage!(
                    info,
                    self.question.context,
                    self.question.kind,
                    "input_tokens_fallback_counted",
                    elapsed = ?started.elapsed(),
                    input_tokens = tokens
                );
            }
            Err(error) => {
                let stage = if error.unsupported() {
                    "input_tokens_fallback_count_skipped"
                } else {
                    "input_tokens_fallback_count_failed"
                };
                self.log_count_outcome(stage, started, &error);
            }
        }
    }
}
