use std::sync::Arc;
use std::time::Duration;

use chatbot_features::promptcomposer::Composer;
use chatbot_features::response::Renderer;
use chatbot_guard::promptguard::BlockingGuard;
use chatbot_observability::Metrics;
use chatbot_provider::ai::{Generator, ResponseFormat};
use chatbot_session::messages::Catalog;
use serde_json::{Map, Value};
use thiserror::Error;

use super::memory::Memory;
use super::runtime::Runtime;

pub const RESPONSE_FORMAT_NAME: &str = "bot_response";

pub struct Parts<M> {
    pub generator: Arc<dyn Generator>,
    pub composer: Arc<Composer>,
    pub guard: BlockingGuard,
    pub memory: M,
    pub renderer: Arc<Renderer>,
    pub messages: Arc<Catalog>,
    pub metrics: Arc<Metrics>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub generation_timeout: Duration,
    pub vision_timeout: Duration,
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

pub struct Controller<R, M = chatbot_session::Store> {
    pub(super) parts: Parts<M>,
    pub(super) settings: Settings,
    pub(super) response_format: ResponseFormat,
    pub(super) runtime: R,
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
