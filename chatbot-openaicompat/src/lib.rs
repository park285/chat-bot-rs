mod breaker;
mod calls;
mod citations;
mod edit;
mod error;
mod exchange;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
mod image;
mod meter;
mod payload;
mod preset;
mod stream;
#[cfg(test)]
mod tests;
mod text;
mod wire;

use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_observability::analytics::{self, Recorder};
use hyper::body::Bytes;
use reqwest::header::HeaderValue;
use tokio::time::Instant;
use zeroize::Zeroizing;

use self::breaker::Breaker;
use self::calls::{Exchange, JSON, Route};
use self::meter::Receipt;
use self::payload::Mode;
use chatbot_provider::ai::attempt::{self, Failed, Label, Policy, Probe};
use chatbot_provider::ai::llm::{InstructionProfile, adapt_instruction_messages};
use chatbot_provider::ai::{
    BoxError, CompletionRequest, CompletionResult, Counting, Generation, GenerationError,
    Generator, ImageGenerationRequest, ImageGenerationResult, InputTokenCounter, Message,
    REASONING_EFFORT_LOWEST, TransportError,
};
use chatbot_provider::config::Breaker as BreakerSettings;

pub use self::error::{Error, InvalidRequest, Malformed, Unsupported};

pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
const BREAKER_NAME: &str = "openaicompat.openai_responses";

#[derive(Clone)]
pub struct Settings<'a> {
    pub base_url: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
    pub reasoning_effort: &'a str,
    pub policy: Policy,
    pub breaker: Option<BreakerSettings>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    #[error("responses model is empty")]
    EmptyModel,
    #[error("responses api key is empty")]
    EmptyApiKey,
    #[error("api key is not a valid header value")]
    InvalidApiKey,
}

#[derive(Debug)]
struct Preset {
    model: String,
    reasoning_effort: String,
}

impl Preset {
    fn model<'a>(&'a self, request: &'a CompletionRequest) -> &'a str {
        request.model.as_deref().unwrap_or(&self.model)
    }

    fn reasoning_effort<'a>(&'a self, request: &'a CompletionRequest) -> Option<&'a str> {
        let effort = match request.reasoning_effort.as_deref() {
            Some(REASONING_EFFORT_LOWEST) if self.model(request) == "gpt-6.1-sol" => "low",
            Some(REASONING_EFFORT_LOWEST) => "none",
            None => &self.reasoning_effort,
            Some(requested) => requested,
        };
        (!effort.is_empty()).then_some(effort)
    }

    fn adapt(request: &CompletionRequest) -> Result<Vec<Message>, Error> {
        adapt_instruction_messages(&request.messages, InstructionProfile::OpenAi)
            .map_err(Error::Instructions)
    }
}

pub struct Client {
    preset: Preset,
    base_url: String,
    authorization: HeaderValue,
    policy: Policy,
    breaker: Option<Breaker>,
    http: reqwest::Client,
    recorder: Option<Arc<dyn Recorder>>,
}

#[derive(Clone, Copy)]
struct Call {
    policy: Policy,
    deadline: Instant,
    operation: &'static str,
    route: Route,
}

impl Client {
    pub fn new(
        settings: &Settings<'_>,
        http: reqwest::Client,
        recorder: Option<Arc<dyn Recorder>>,
    ) -> Result<Self, SettingsError> {
        let model = settings.model.trim();
        let api_key = settings.api_key.trim();
        if model.is_empty() {
            return Err(SettingsError::EmptyModel);
        }
        if api_key.is_empty() {
            return Err(SettingsError::EmptyApiKey);
        }
        let authorization = bearer(api_key)?;
        Ok(Self {
            preset: Preset {
                model: model.to_owned(),
                reasoning_effort: settings.reasoning_effort.trim().to_owned(),
            },
            base_url: settings.base_url.trim().trim_end_matches('/').to_owned(),
            authorization,
            policy: settings.policy,
            breaker: settings
                .breaker
                .map(|breaker| Breaker::new(BREAKER_NAME, breaker)),
            http,
            recorder,
        })
    }

    pub async fn complete(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<CompletionResult, Error> {
        self.complete_labeled(None, request, deadline).await
    }

    pub async fn complete_labeled(
        &self,
        label: Option<&str>,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<CompletionResult, Error> {
        self.complete_metered(label, request, deadline).await.0
    }

    async fn complete_metered(
        &self,
        label: Option<&str>,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> (Result<CompletionResult, Error>, Option<Receipt>) {
        let spent = Mutex::default();
        let result = match self.completion_call(label, request, deadline) {
            Ok((exchange, call)) => {
                let (exchange, slot) = (&exchange, &spent);
                self.run(call, |probe| async move {
                    self.completion(exchange, &probe, slot).await
                })
                .await
            }
            Err(error) => Err(error),
        };
        (
            result,
            spent.into_inner().unwrap_or_else(PoisonError::into_inner),
        )
    }

    fn completion_call<'a>(
        &'a self,
        label: Option<&'a str>,
        request: &'a CompletionRequest,
        deadline: Instant,
    ) -> Result<(Exchange<'a>, Call), Error> {
        if !request.videos.is_empty() {
            return Err(Error::Unsupported(Unsupported::VideoInput));
        }
        let required_search = request.web_search.required();
        let (operation, policy) = if required_search {
            (
                "grounding",
                request.attempt_policy(self.policy).without_hedge(),
            )
        } else {
            ("generation", request.attempt_policy(self.policy))
        };
        let route = Route::Responses;
        let body = payload::responses_body(&self.preset, request, Mode::Stream)?;
        let exchange = Exchange {
            route,
            body: encode(&body)?,
            content_type: JSON,
            model: self.preset.model(request),
            operation: analytics::operation(label, operation),
            format: "",
            required_search,
            exempt_bad_request: false,
        };
        let call = Call {
            policy,
            deadline,
            operation,
            route,
        };
        Ok((exchange, call))
    }

    pub async fn generate_image(
        &self,
        request: &ImageGenerationRequest,
        deadline: Instant,
    ) -> Result<ImageGenerationResult, Error> {
        if request.prompt.trim().is_empty() {
            return Err(Error::InvalidRequest(InvalidRequest::EmptyPrompt));
        }
        let model = request.model.as_deref().unwrap_or(&self.preset.model);
        let exchange = Exchange {
            route: Route::Image,
            body: encode(&image::body(request, model))?,
            content_type: JSON,
            model,
            operation: "image_generation",
            format: image::output_format(request),
            required_search: false,
            exempt_bad_request: request.input_fidelity.is_some(),
        };
        let call = Call {
            policy: self.policy.single(),
            deadline,
            operation: "image_generation",
            route: Route::Image,
        };
        let exchange = &exchange;
        self.run(
            call,
            |probe| async move { self.image(exchange, &probe).await },
        )
        .await
    }

    pub async fn generate_image_edit(
        &self,
        request: &ImageGenerationRequest,
        deadline: Instant,
    ) -> Result<ImageGenerationResult, Error> {
        let multipart = edit::multipart(request, edit::validate(request)?)?;
        let exchange = Exchange {
            route: Route::Edit,
            body: multipart.body.into(),
            content_type: &multipart.content_type,
            model: request.model.as_deref().unwrap_or_default(),
            operation: "image_edit",
            format: image::output_format(request),
            required_search: false,
            exempt_bad_request: false,
        };
        let policy = Policy {
            header_timeout: deadline.saturating_duration_since(Instant::now()),
            ..self.policy.single()
        };
        let call = Call {
            policy,
            deadline,
            operation: "image_edit",
            route: Route::Edit,
        };
        let exchange = &exchange;
        self.run(
            call,
            |probe| async move { self.image(exchange, &probe).await },
        )
        .await
    }

    pub async fn count_input_tokens(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<u64, Error> {
        if !request.videos.is_empty() {
            return Err(Error::Unsupported(Unsupported::VideoInput));
        }
        let body = payload::responses_body(&self.preset, request, Mode::InputTokens)?;
        let exchange = Exchange {
            route: Route::InputTokens,
            body: encode(&body)?,
            content_type: JSON,
            model: self.preset.model(request),
            operation: "input_tokens",
            format: "",
            required_search: false,
            exempt_bad_request: false,
        };
        let call = Call {
            policy: self.policy.without_hedge(),
            deadline,
            operation: "input_tokens",
            route: Route::InputTokens,
        };
        let exchange = &exchange;
        self.run(call, |probe| async move {
            self.input_tokens(exchange, &probe).await
        })
        .await
    }

    async fn run<T, F, Fut>(&self, call: Call, mut start: F) -> Result<T, Error>
    where
        F: FnMut(Probe) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        let label = Label {
            provider: analytics::Provider::OpenAi,
            operation: call.operation,
        };
        let launched = AtomicU32::new(0);
        let counted = |probe| {
            launched.fetch_add(1, Ordering::Relaxed);
            start(probe)
        };
        attempt::run(call.policy, call.deadline, label, counted)
            .await
            .map_err(|failed| match failed {
                Failed::Provider(Error::BreakerOpen) if launched.load(Ordering::Relaxed) > 1 => {
                    Error::BreakerOpenAfterAttempt
                }
                Failed::Provider(error) => error,
                Failed::HeaderTimeout(_) => {
                    Error::Transport(TransportError::new(call.route.transport(), true))
                }
                Failed::Deadline => Error::Deadline,
            })
    }
}

fn bearer(api_key: &str) -> Result<HeaderValue, SettingsError> {
    let mut raw = Zeroizing::new(String::with_capacity("Bearer ".len() + api_key.len()));
    raw.push_str("Bearer ");
    raw.push_str(api_key);
    let mut value = HeaderValue::from_str(&raw).map_err(|_| SettingsError::InvalidApiKey)?;
    value.set_sensitive(true);
    Ok(value)
}

fn encode(body: &serde_json::Value) -> Result<Bytes, Error> {
    serde_json::to_vec(body)
        .map(Bytes::from)
        .map_err(|_| Error::InvalidRequest(InvalidRequest::Body))
}

impl Generator for Client {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            let (result, spent) = self.complete_metered(operation, request, deadline).await;
            result.map_err(|error| {
                let partial = spent.as_ref().map_or_default(Receipt::completion);
                GenerationError::new(partial, error)
            })
        })
    }

    fn input_token_counter(&self) -> Option<&dyn InputTokenCounter> {
        Some(self)
    }
}

impl InputTokenCounter for Client {
    fn count_input_tokens<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
    ) -> Counting<'a> {
        Box::pin(async move {
            Self::count_input_tokens(self, request, deadline)
                .await
                .map_err(BoxError::from)
        })
    }
}
