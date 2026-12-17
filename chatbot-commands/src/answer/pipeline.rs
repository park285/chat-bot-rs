mod generate;
mod respond;

use std::future::Future;
use std::sync::Arc;

use chatbot_features::parse::CommandKind;
use chatbot_features::persona::PersonaId;
use chatbot_features::types::{MessageContext, resolve_stored_model};
use chatbot_features::usage::{Answer, Content, StoredReply, Tokens};
use chatbot_platform::digest::log_ref;
use chatbot_platform::observability::answermetrics::DeliveryPhase;
use chatbot_platform::observability::deliverylatency::{Observer, Tracker};
use chatbot_platform::offload::Offload;
use chatbot_platform::promptguard::{Enforcement, Source};
use chatbot_provider::ai::{CompletionResult, InputImage, TokenUsage};
use tokio::time::{Instant, timeout_at};

use super::delivery::should_mention;
use super::engine::{Engine, Generated};
use super::guarded;
use super::memory::Memory;
use super::output::{Output, OutputError, Presenter, validate};
use super::{Controller, MAX_VISION_IMAGE_BYTES, MAX_VISION_IMAGES, Question, Runtime, Staging};

pub const IMAGE_DETAIL: &str = "auto";

static PRESENTATION: Offload = Offload::new(16 << 10, 2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedImage {
    pub data: Vec<u8>,
    pub mime_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImagePreparation {
    Ready(Vec<PreparedImage>),
    Notice(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub context: &'a MessageContext,
    pub prompt: &'a str,
    pub deadline: Instant,
}

#[derive(Clone, Copy, Debug)]
pub struct Inquiry<'a> {
    pub question: Question<'a>,
    pub deadline: Instant,
    pub started: Instant,
}

impl<'a> Ask<'a> {
    fn inquiry(self, kind: CommandKind) -> Inquiry<'a> {
        Inquiry {
            question: Question {
                context: self.context,
                prompt: self.prompt,
                kind,
            },
            deadline: self.deadline,
            started: Instant::now(),
        }
    }
}

pub enum Plan {
    Text,
    Image(Vec<InputImage>),
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    #[tracing::instrument(skip_all, fields(question_ref = %log_ref(ask.context.canonical_message_id.trim())))]
    pub async fn ask(&self, ask: Ask<'_>) {
        let inquiry = ask.inquiry(CommandKind::Ask);
        if self.admit(&inquiry).await {
            Box::pin(self.answer(&inquiry, Plan::Text)).await;
        }
    }

    #[tracing::instrument(skip_all, fields(question_ref = %log_ref(ask.context.canonical_message_id.trim())))]
    pub async fn ask_image<P>(&self, ask: Ask<'_>, prepare: P)
    where
        P: Future<Output = ImagePreparation> + Send,
    {
        let inquiry = ask.inquiry(CommandKind::AskImage);
        if !self.admit(&inquiry).await {
            return;
        }
        if let Ok(prepared) = timeout_at(inquiry.deadline, prepare).await {
            self.prepared(&inquiry, prepared).await;
        } else {
            tracing::warn!(room = %ask.context.room_id, "image_answer_preparation_timed_out");
            self.runtime.report_usage_failure(ask.context).await;
        }
    }

    async fn prepared(&self, inquiry: &Inquiry<'_>, prepared: ImagePreparation) {
        match prepared {
            ImagePreparation::Ready(images) if valid_images(&images) => {
                let images = images.into_iter().map(input_image).collect();
                Box::pin(self.answer(inquiry, Plan::Image(images))).await;
            }
            ImagePreparation::Notice(text) if !text.trim().is_empty() => {
                self.stage_notice(inquiry, text).await;
            }
            ImagePreparation::Ready(_) | ImagePreparation::Notice(_) => {
                let context = inquiry.question.context;
                tracing::warn!(room = %context.room_id, "invalid_generation_preparation");
                self.runtime.report_usage_failure(context).await;
            }
        }
    }

    async fn admit(&self, inquiry: &Inquiry<'_>) -> bool {
        let question = inquiry.question;
        let context = question.context;
        let Some(stored) = self.load(context).await else {
            return false;
        };
        if let Some(stored) = stored {
            stage!(debug, context, question.kind, "start");
            self.resume(question, &stored).await;
            return false;
        }
        if !self.guarded(question, Source::UserPrompt, false).await {
            return false;
        }
        stage!(debug, context, question.kind, "start");
        true
    }

    async fn load(&self, context: &MessageContext) -> Option<Option<StoredReply>> {
        match self.runtime.load_reply(context).await {
            Ok(stored) => Some(stored),
            Err(error) => {
                self.runtime.outbox_failure(context, &error).await;
                None
            }
        }
    }

    pub(super) async fn guarded(
        &self,
        question: Question<'_>,
        source: Source,
        resuming: bool,
    ) -> bool {
        let checked = self
            .parts
            .guard
            .check(question.prompt.to_owned(), source, Enforcement::Interactive)
            .await;
        match checked {
            Ok(_) => true,
            Err(chatbot_platform::promptguard::CheckError::GuardUnavailable) if resuming => {
                self.runtime.report_usage_failure(question.context).await;
                false
            }
            Err(error) => {
                self.runtime.guard_failure(question.context, &error).await;
                false
            }
        }
    }

    async fn stage_notice(&self, inquiry: &Inquiry<'_>, reply_text: String) {
        let staging = Staging {
            reply_text,
            content: Content::Notice,
        };
        let context = inquiry.question.context;
        match self.runtime.stage_reply(context, staging).await {
            Ok(stored) => self.deliver(inquiry.question, &stored, None).await,
            Err(error) => self.runtime.outbox_failure(context, &error).await,
        }
    }

    async fn answer(&self, inquiry: &Inquiry<'_>, plan: Plan) {
        let engine = Engine {
            controller: self,
            question: inquiry.question,
            deadline: inquiry.deadline,
        };
        let messages = match engine.compose().await {
            Ok(messages) => messages,
            Err(failure) => return self.compose_failed(inquiry, failure).await,
        };
        if let Some(generated) = self.generate(inquiry, plan, messages).await {
            self.publish(inquiry, generated).await;
        }
    }

    async fn handle_output_error(&self, inquiry: &Inquiry<'_>, error: &OutputError) {
        if matches!(error, OutputError::Canceled) {
            tracing::warn!(
                room = %inquiry.question.context.room_id,
                "answer_output_offload_canceled"
            );
            self.runtime
                .report_usage_failure(inquiry.question.context)
                .await;
            return;
        }
        self.answer_blocked(inquiry, error).await;
    }

    async fn publish(&self, inquiry: &Inquiry<'_>, mut generated: Generated) {
        let observer: Arc<dyn Observer> = Arc::clone(&self.parts.metrics) as Arc<dyn Observer>;
        let latency = Tracker::start(observer);
        let started = Instant::now();
        let output = self.output(inquiry.question, &mut generated).await;
        latency.since(DeliveryPhase::OutputPrepare, started);
        let output = match output {
            Ok(output) => output,
            Err(error) => return self.handle_output_error(inquiry, &error).await,
        };
        let staging = self.staging(inquiry.question, output, &generated.answer);
        let context = inquiry.question.context;
        let started = Instant::now();
        let staged = self.runtime.stage_reply(context, staging).await;
        latency.since(DeliveryPhase::OutboxStage, started);
        match staged {
            Ok(stored) => {
                self.deliver(inquiry.question, &stored, Some(&latency))
                    .await;
            }
            Err(error) => self.runtime.outbox_failure(context, &error).await,
        }
    }

    async fn present(
        &self,
        question: &Question<'_>,
        completion: &CompletionResult,
        parsed: Option<
            Result<
                chatbot_features::response::AssistantResponse,
                chatbot_features::response::Error,
            >,
        >,
    ) -> Result<Output, OutputError> {
        let now = (self.parts.clock)();
        let kind = question.kind;
        if PRESENTATION.fits_inline(completion.text.len()) {
            let presenter = Presenter {
                renderer: &self.parts.renderer,
                now,
                context: question.context,
                prompt: question.prompt,
                kind,
            };
            return presenter.prepare_with(completion, parsed);
        }
        let renderer = Arc::clone(&self.parts.renderer);
        let context = question.context.clone();
        let prompt = question.prompt.to_owned();
        let completion = completion.clone();
        PRESENTATION
            .try_run(move || {
                let presenter = Presenter {
                    renderer: &renderer,
                    now,
                    context: &context,
                    prompt: &prompt,
                    kind,
                };
                presenter.prepare_with(&completion, parsed)
            })
            .await
            .map_err(|_| OutputError::Canceled)?
    }

    async fn output(
        &self,
        question: Question<'_>,
        generated: &mut Generated,
    ) -> Result<Output, OutputError> {
        let output = self
            .present(&question, &generated.answer, generated.parsed.take())
            .await?;
        let (mut output, checked) = guarded::check(&generated.protection, move |protection| {
            let checked = validate(protection, &output);
            (output, checked)
        })
        .await
        .map_err(|_| OutputError::Canceled)?;
        checked?;
        if should_mention(question.kind, true) && output.artifact.is_none() {
            output.reply_text = self
                .runtime
                .mention_answer(question.context, output.reply_text)
                .await;
        }
        Ok(output)
    }

    fn staging(
        &self,
        question: Question<'_>,
        output: Output,
        completion: &CompletionResult,
    ) -> Staging {
        let context = question.context;
        let model =
            resolve_stored_model([self.settings.chat_model.as_str(), completion.model.as_str()])
                .unwrap_or_default();
        let persona = PersonaId::from_stored(context.persona_id.as_deref().unwrap_or_default())
            .unwrap_or_default()
            .config_key();
        Staging {
            reply_text: output.reply_text,
            content: Content::Answer(Box::new(Answer {
                storage_text: output.storage_text,
                artifact: output.artifact,
                tokens: tokens(completion.usage),
                model: model.to_owned(),
                active_session_id: context.active_session_id.clone(),
                session_thread_id: context.session_thread_key().unwrap_or_default().to_owned(),
                persona: persona.to_owned(),
                image_prompt: question.kind == CommandKind::AskImage,
            })),
        }
    }
}

fn tokens(usage: TokenUsage) -> Tokens {
    let column = |value: i64| u64::try_from(value).unwrap_or_default();
    Tokens {
        input: column(usage.input),
        output: column(usage.output),
        total: column(usage.total),
        cached_input: column(usage.cached_input),
        reasoning_output: column(usage.reasoning_output),
    }
}

fn input_image(image: PreparedImage) -> InputImage {
    InputImage {
        data: image.data.into(),
        mime_type: image.mime_type,
        detail: IMAGE_DETAIL.to_owned(),
    }
}

fn valid_images(images: &[PreparedImage]) -> bool {
    !images.is_empty()
        && images.len() <= MAX_VISION_IMAGES
        && images
            .iter()
            .all(|image| !image.data.is_empty() && image.data.len() <= MAX_VISION_IMAGE_BYTES)
}
