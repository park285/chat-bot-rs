macro_rules! stage {
    ($level:ident, $context:expr, $kind:expr, $stage:expr $(, $($field:tt)+)?) => {
        tracing::$level!(
            room = %$context.room_id,
            thread_id = %$context.thread_id,
            session_thread_id = %$context.session_thread_key().unwrap_or_default(),
            user_id = %chatbot_platform::digest::log_ref(&$context.user_id),
            command_kind = $kind.as_str(),
            stage = $stage,
            $($($field)+,)?
            "answer_pipeline_stage"
        )
    };
}

mod cache;
pub mod context;
mod delivery;
mod engine;
pub mod failure;
mod finalize;
pub(crate) mod guarded;
mod memory;
pub mod output;
mod pipeline;
pub mod progress;
pub mod promise;
pub mod video;

#[cfg(test)]
mod tests;

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_platform::observability::Metrics;
use chatbot_platform::observability::deliverylatency::Tracker;
use chatbot_platform::promptguard::BlockingGuard;
use serde_json::{Map, Value};
use thiserror::Error;

pub use cache::{SHARED_PROMPT_CACHE_KEY, prompt_cache_key};
pub use memory::Memory;
pub use pipeline::{Ask, IMAGE_DETAIL, ImagePreparation, PreparedImage};

use chatbot_features::irisreply::{Delivery, Unconfirmed};
use chatbot_features::parse::CommandKind;
use chatbot_features::promptcomposer::Composer;
use chatbot_features::response::Renderer;
use chatbot_features::types::{GuardReporter, MessageContext, PolicyReplier};
use chatbot_features::usage::{Content, StoredReply};
use chatbot_provider::ai::{Generator, ResponseFormat};
use chatbot_provider::websearch::Grounder;
use chatbot_state::messages::Catalog;

pub const DEPENDENCY_TIMEOUT: Duration = Duration::from_secs(10);
pub const RESPONSE_FORMAT_NAME: &str = "bot_response";
pub const MAX_VISION_IMAGES: usize = chatbot_features::media::MAX_MEDIA_COUNT;
pub const MAX_VISION_IMAGE_BYTES: usize = chatbot_features::media::MAX_IMAGE_BYTES;

pub trait Runtime: GuardReporter + PolicyReplier + Send + Sync + 'static {
    type OutboxError: fmt::Display + Send + Sync;

    fn begin_generation(
        &self,
        context: &MessageContext,
        deadline: tokio::time::Instant,
    ) -> impl Future<Output = bool> + Send;

    fn begin_delivery(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn load_reply(
        &self,
        context: &MessageContext,
    ) -> impl Future<Output = Result<Option<StoredReply>, Self::OutboxError>> + Send;

    fn stage_reply(
        &self,
        context: &MessageContext,
        staging: Staging,
    ) -> impl Future<Output = Result<StoredReply, Self::OutboxError>> + Send;

    fn mark_reply_delivered(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn clear_reply(&self, context: &MessageContext) -> impl Future<Output = bool> + Send;

    fn send_answer(
        &self,
        context: &MessageContext,
        outgoing: Outgoing<'_>,
    ) -> impl Future<Output = Delivery> + Send;

    fn outbox_failure(
        &self,
        context: &MessageContext,
        error: &Self::OutboxError,
    ) -> impl Future<Output = ()> + Send;

    fn report_usage_failure(&self, context: &MessageContext) -> impl Future<Output = ()> + Send;

    fn report_unconfirmed(
        &self,
        context: &MessageContext,
        failure: Unconfirmed,
    ) -> impl Future<Output = ()> + Send;

    fn mention_answer(
        &self,
        context: &MessageContext,
        answer: String,
    ) -> impl Future<Output = String> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    pub context: &'a MessageContext,
    pub prompt: &'a str,
    pub kind: CommandKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staging {
    pub reply_text: String,
    pub content: Content,
}

#[derive(Clone, Copy)]
pub struct Outgoing<'a> {
    pub reply: &'a StoredReply,
    pub mention: bool,
    pub latency: Option<&'a Tracker>,
}

pub struct Parts<M> {
    pub generator: Arc<dyn Generator>,
    pub composer: Arc<Composer>,
    pub guard: BlockingGuard,
    pub memory: M,
    pub renderer: Arc<Renderer>,
    pub messages: Arc<Catalog>,
    pub metrics: Arc<Metrics>,
    pub grounder: Option<Arc<dyn Grounder>>,
    pub clock: fn() -> SystemTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub generation_timeout: Duration,
    pub vision_timeout: Duration,
    pub grounding_timeout: Duration,
    pub first_notice_delay: Duration,
    pub second_notice_delay: Duration,
    pub append_timeout: Duration,
    pub image_vision_min_budget: Duration,
    pub chat_model: String,
    pub image_model: Option<String>,
    pub native_web_search: bool,
    pub response_schema: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SetupError {
    #[error("answer {0} must be positive")]
    Timeout(&'static str),
    #[error("structured output schema is required")]
    ResponseSchemaRequired,
}

pub struct Controller<R, M = chatbot_state::session::Store> {
    parts: Parts<M>,
    settings: Settings,
    response_format: ResponseFormat,
    runtime: R,
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    pub fn new(parts: Parts<M>, settings: Settings, runtime: R) -> Result<Self, SetupError> {
        for (name, value) in [
            ("generation timeout", settings.generation_timeout),
            ("vision timeout", settings.vision_timeout),
            ("append timeout", settings.append_timeout),
        ] {
            if value.is_zero() {
                return Err(SetupError::Timeout(name));
            }
        }
        if parts.grounder.is_some() && settings.grounding_timeout.is_zero() {
            return Err(SetupError::Timeout("grounding timeout"));
        }
        if settings.response_schema.is_empty() {
            return Err(SetupError::ResponseSchemaRequired);
        }
        let response_format = ResponseFormat {
            name: RESPONSE_FORMAT_NAME.to_owned(),
            schema: settings.response_schema.clone(),
            strict: true,
        };
        Ok(Self {
            parts,
            settings,
            response_format,
            runtime,
        })
    }

    pub const fn runtime(&self) -> &R {
        &self.runtime
    }
}
