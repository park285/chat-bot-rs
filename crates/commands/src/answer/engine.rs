mod budget;
mod correction;
pub mod grounding;
mod media;

use std::fmt;
use std::sync::Arc;

use chatbot_features::persona::PersonaId;
use chatbot_features::promptcomposer::ComposeError;
use chatbot_features::response::{self, AssistantResponse};
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Failure, Message, VideoProcessing, provider_failure,
};
use chatbot_session::prompt::GenerationProtection;
use chatbot_session::{Session, SessionRevision, StoreError};
use tokio::time::{Instant, timeout_at};

use super::context::insert_context;
use super::failure::GenerationFailure;
use super::guarded;
use super::memory::Memory;
use super::{Controller, DEPENDENCY_TIMEOUT, Question, Runtime};

#[derive(Debug)]
pub enum LoadError {
    Store(StoreError),
    Deadline,
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) | Self::Deadline => formatter.write_str("load answer session"),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(source) => Some(source),
            Self::Deadline => Some(&chatbot_provider::ai::DeadlineExceeded),
        }
    }
}

#[derive(Debug)]
pub enum ComposeFailure {
    SessionLoad(LoadError),
    Compose(ComposeError),
}

impl From<ComposeFailure> for GenerationFailure {
    fn from(failure: ComposeFailure) -> Self {
        match failure {
            ComposeFailure::SessionLoad(source) => Self::SessionLoad(source),
            ComposeFailure::Compose(source) => Self::Compose(source),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steps {
    pub revision: SessionRevision,
    pub correct_promise: bool,
    pub fill_input_tokens: bool,
}

pub struct Composed {
    pub messages: Vec<Message>,
    pub revision: SessionRevision,
}

struct Prepared {
    protection: Arc<GenerationProtection>,
    input_tokens: Option<i64>,
}

pub struct Generated {
    pub answer: CompletionResult,
    pub protection: Arc<GenerationProtection>,
    pub parsed: Option<Result<AssistantResponse, response::Error>>,
}

pub struct Engine<'a, R, M> {
    pub controller: &'a Controller<R, M>,
    pub question: Question<'a>,
    pub deadline: Instant,
}

impl<R: Runtime, M: Memory> Engine<'_, R, M> {
    pub fn dependency_deadline(&self) -> Instant {
        let timeout = self
            .controller
            .settings
            .generation_timeout
            .min(DEPENDENCY_TIMEOUT);
        self.deadline.min(Instant::now() + timeout)
    }

    pub async fn compose(&self) -> Result<Composed, ComposeFailure> {
        let context = self.question.context;
        let kind = self.question.kind;
        let started = Instant::now();
        let session = self
            .load_session()
            .await
            .map_err(ComposeFailure::SessionLoad)?;
        stage!(
            debug,
            context,
            kind,
            "prompt_inputs_loaded",
            elapsed = ?started.elapsed(),
            session_turns = session.turns.len()
        );
        let started = Instant::now();
        let messages = self
            .controller
            .parts
            .composer
            .compose(self.persona(), &session, self.question.prompt)
            .await
            .map_err(ComposeFailure::Compose)?;
        stage!(
            debug,
            context,
            kind,
            "prompt_composed",
            elapsed = ?started.elapsed(),
            message_count = messages.len()
        );
        Ok(Composed {
            messages,
            revision: session.revision,
        })
    }

    async fn load_session(&self) -> Result<Session, LoadError> {
        let deadline = self.dependency_deadline();
        let session_id = &self.question.context.active_session_id;
        timeout_at(deadline, self.controller.parts.memory.load(session_id))
            .await
            .map_err(|_| LoadError::Deadline)?
            .map_err(LoadError::Store)
    }

    fn persona(&self) -> PersonaId {
        let context = self.question.context;
        let stored = context.persona_id.as_deref().unwrap_or_default();
        PersonaId::from_stored(stored).unwrap_or_else(|| {
            tracing::warn!(room = %context.room_id, persona = stored, "persona_prompt_missing");
            PersonaId::Default
        })
    }

    pub async fn generate(
        &self,
        request: &CompletionRequest,
    ) -> Result<CompletionResult, GenerationFailure> {
        let generator = &self.controller.parts.generator;
        timeout_at(
            self.deadline,
            generator.generate(request, self.deadline, None),
        )
        .await
        .map_err(|_| GenerationFailure::Deadline)?
        .map_err(GenerationFailure::Provider)
    }

    pub(super) async fn begin_generation(&self) -> Result<(), GenerationFailure> {
        self.controller
            .runtime
            .begin_generation(self.question.context, self.deadline)
            .await
            .then_some(())
            .ok_or(GenerationFailure::NotStarted)
    }

    pub async fn complete_question(
        &self,
        request: &mut CompletionRequest,
        pinned: Vec<Message>,
        mut steps: Steps,
        reusable_protection: Option<Arc<GenerationProtection>>,
    ) -> Result<Generated, GenerationFailure> {
        let (pinned, input_tokens, messages_changed) = self
            .prepare_request(request, pinned, &mut steps.revision)
            .await?;
        let reusable = (!messages_changed).then_some(reusable_protection).flatten();
        let prepared = self
            .authorize(&request.messages, input_tokens, reusable)
            .await?;
        match self.complete(request, steps, prepared).await {
            Err(GenerationFailure::Provider(error)) if agentic_rejected(request, &error) => {
                self.retry_static(request, &pinned, steps).await
            }
            other => other,
        }
    }

    async fn authorize(
        &self,
        messages: &[Message],
        input_tokens: Option<i64>,
        reusable: Option<Arc<GenerationProtection>>,
    ) -> Result<Prepared, GenerationFailure> {
        let protection = match reusable {
            Some(protection) => protection,
            None => self.protect(messages).await?,
        };
        if self.question.kind == chatbot_emoticon::parse::CommandKind::AskImage
            || self.controller.parts.grounder.is_none()
        {
            self.begin_generation().await?;
        }
        Ok(Prepared {
            protection,
            input_tokens,
        })
    }

    async fn retry_static(
        &self,
        request: &mut CompletionRequest,
        pinned: &[Message],
        mut steps: Steps,
    ) -> Result<Generated, GenerationFailure> {
        request.video_fps = super::video::use_static_processing(&mut request.videos);
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "video_agentic_rejected_switched_to_static",
            model = request.model.as_deref().unwrap_or_default(),
            videos = request.videos.len(),
            video_fps = request.video_fps.unwrap_or_default()
        );
        let (input_tokens, _) = self
            .prepare_messages(request, pinned, &mut steps.revision)
            .await?;
        let prepared = Prepared {
            input_tokens,
            protection: self.protect(&request.messages).await?,
        };
        self.complete(request, steps, prepared).await
    }

    async fn prepare_request(
        &self,
        request: &mut CompletionRequest,
        mut pinned: Vec<Message>,
        revision: &mut SessionRevision,
    ) -> Result<(Vec<Message>, Option<i64>, bool), GenerationFailure> {
        let inputs = self.video_inputs()?;
        if inputs.is_none() && self.question.kind == chatbot_emoticon::parse::CommandKind::AskImage
        {
            return Ok((pinned, None, false));
        }
        let changed = if let Some(inputs) = inputs {
            request.videos = inputs.videos;
            request.video_clip = inputs.clip;
            request.disable_retries = true;
            insert_context(
                &mut request.messages,
                std::slice::from_ref(&inputs.instruction),
            );
            pinned.push(inputs.instruction);
            self.select_video_processing(request).await?;
            true
        } else {
            false
        };
        let (tokens, recomposed) = self.prepare_messages(request, &pinned, revision).await?;
        Ok((pinned, tokens, changed || recomposed))
    }

    pub async fn protect(
        &self,
        messages: &[Message],
    ) -> Result<Arc<GenerationProtection>, GenerationFailure> {
        if Instant::now() >= self.deadline {
            return Err(GenerationFailure::Deadline);
        }
        timeout_at(self.deadline, guarded::protect(messages))
            .await
            .map_err(|_| GenerationFailure::Deadline)?
            .map_err(GenerationFailure::Unprotected)
    }

    async fn complete(
        &self,
        request: &CompletionRequest,
        steps: Steps,
        prepared: Prepared,
    ) -> Result<Generated, GenerationFailure> {
        let mut answer = self.generate(request).await?;
        if steps.fill_input_tokens
            && answer.needs_input_count()
            && let Some(count) = prepared.input_tokens
        {
            answer.apply_input_count(count);
        }
        let (answer, parsed, corrected) = if steps.correct_promise {
            self.correct_promise_only(request, answer).await?
        } else {
            (answer, None, None)
        };
        let protection = corrected.unwrap_or(prepared.protection);
        Ok(Generated {
            answer,
            protection,
            parsed,
        })
    }
}

fn agentic_rejected(
    request: &CompletionRequest,
    error: &chatbot_provider::ai::GenerationError,
) -> bool {
    provider_failure(error) == Some(Failure::AgenticVideoUnsupported)
        && request
            .videos
            .iter()
            .any(|video| video.processing == VideoProcessing::Agentic)
        && error.rejected()
}
