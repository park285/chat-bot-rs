mod auth;
mod error;
mod image;
mod request;
mod response;
mod stream;
#[cfg(test)]
mod tests;
mod video;

use std::mem::DropGuard;
use std::sync::{Arc, Mutex, PoisonError};

use chatbot_observability::analytics::{self, Observation, Provider};
use chatbot_platform::jsonstrict::JsonObject;
use chatbot_platform::weburl;
use hyper::body::Bytes;
use reqwest::Response;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use tokio::time::Instant;

use chatbot_provider::ai::DeadlineExceeded;
use chatbot_provider::ai::attempt::{self, Failed, Label, Policy, Probe};
use chatbot_provider::ai::exchange::{
    Meter, SharedRecorder, outcome, read_error_body, read_limited, status_error, transport_error,
};
use chatbot_provider::ai::{
    BoxError, CompletionRequest, CompletionResult, Counting, Estimating, Failure, Generation,
    GenerationError, Generator, InputTokenCounter, TransportError, VideoEstimator,
};
use chatbot_provider::config::{Gemini, Vertex};
use request::{Built, Kind};
use response::{StreamFailure, Streamed};
use stream::{ApiError, Chunk, CountBody, ScanError, Scanner};

pub use auth::{Credentials, CredentialsError, TokenError, Tokens};
pub use chatbot_provider::config::ImageThinkingLevel;
pub use error::{
    ClientError, CompleteError, CompleteFailure, CountError, DurationError, Invalid, ProviderError,
    RequestFailure, VideoCountError,
};
pub use image::{ImageError, ImageRequest};
pub use request::{BuildError, ThinkingLevel};
pub use stream::ChunkFailure;

const OPERATION: &str = "vertex ai";
const GENERATION: &str = "generation";
const COUNT_TOKENS: &str = "count_tokens";
const STREAM_METHOD: &str = "streamGenerateContent?alt=sse";
const COUNT_METHOD: &str = "countTokens";
const VERTEX_VERSION: &str = "v1";
const AGENTIC_VERSION: &str = "v1beta1";
const GEMINI_VERSION: &str = "v1beta";
const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/";
const GLOBAL_BASE_URL: &str = "https://aiplatform.googleapis.com/";
const SHARED_REQUEST_TYPE: &str = "x-vertex-ai-llm-shared-request-type";
const SERVER_TIMEOUT: &str = "x-server-timeout";
const API_KEY_HEADER: &str = "x-goog-api-key";
const AGENTIC_REJECTION: &str = "Agentic video processing is not enabled";
const MAX_BODY_BYTES: usize = 1 << 20;

#[derive(Clone, Copy)]
pub struct VertexSettings<'a> {
    pub base_url: &'a str,
    pub project: &'a str,
    pub location: &'a str,
    pub model: &'a str,
    pub thinking_level: &'a str,
    pub service_tier: &'a str,
}

impl<'a> VertexSettings<'a> {
    pub fn new(config: &'a Vertex, model: &'a str) -> Self {
        Self {
            base_url: "",
            project: &config.project,
            location: &config.location,
            model,
            thinking_level: &config.thinking_level,
            service_tier: &config.service_tier,
        }
    }

    pub fn for_image(config: &'a Vertex, model: &'a str) -> Self {
        Self {
            base_url: "",
            project: &config.project,
            location: &config.location,
            model,
            thinking_level: "",
            service_tier: "",
        }
    }
}

#[derive(Clone, Copy)]
pub struct GeminiSettings<'a> {
    pub base_url: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
    pub thinking_level: &'a str,
}

impl<'a> GeminiSettings<'a> {
    pub fn new(config: &'a Gemini, model: &'a str) -> Self {
        Self {
            base_url: "",
            api_key: config.api_key.expose(),
            model,
            thinking_level: &config.thinking_level,
        }
    }

    pub fn for_image(config: &'a Gemini, model: &'a str) -> Self {
        Self {
            base_url: "",
            api_key: config.api_key.expose(),
            model,
            thinking_level: "",
        }
    }
}

#[derive(Clone)]
enum Auth {
    Tokens(Arc<Tokens>),
    Key(HeaderValue),
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    policy: Policy,
    recorder: Option<SharedRecorder>,
    kind: Kind,
    base: String,
    resource: String,
    region: String,
    auth: Auth,
    priority: bool,
    model: String,
    thinking: ThinkingLevel,
}

struct Call<'a> {
    request: &'a CompletionRequest,
    built: &'a Built,
    body: Bytes,
    deadline: Instant,
    operation: &'a str,
    abandoned: &'a Mutex<Option<Streamed>>,
}

#[derive(Clone)]
struct CountCall<'a> {
    model: &'a str,
    agentic: bool,
    body: Bytes,
    deadline: Instant,
}

impl Client {
    pub fn vertex(
        settings: VertexSettings<'_>,
        http: reqwest::Client,
        policy: Policy,
        tokens: Arc<Tokens>,
    ) -> Result<Self, ClientError> {
        let project = required(settings.project, ClientError::ProjectRequired)?;
        let location = required(settings.location, ClientError::LocationRequired)?;
        let model = required(settings.model, ClientError::ModelRequired)?;
        let thinking =
            ThinkingLevel::parse(settings.thinking_level).ok_or(ClientError::ThinkingLevel)?;
        let priority =
            match chatbot_platform::plaintext::lower(settings.service_tier.trim()).as_str() {
                "" | "standard" => false,
                "priority" => true,
                _ => return Err(ClientError::ServiceTier),
            };
        let default_base = if location == "global" {
            GLOBAL_BASE_URL.to_owned()
        } else {
            format!("https://{location}-aiplatform.googleapis.com/")
        };
        Ok(Self {
            http,
            policy,
            recorder: None,
            kind: Kind::Vertex,
            base: base_url(settings.base_url, &default_base)?,
            resource: format!("projects/{project}/locations/{location}/"),
            region: location.to_owned(),
            auth: Auth::Tokens(tokens),
            priority,
            model: model.to_owned(),
            thinking,
        })
    }

    pub fn gemini(
        settings: GeminiSettings<'_>,
        http: reqwest::Client,
        policy: Policy,
    ) -> Result<Self, ClientError> {
        let api_key = required(settings.api_key, ClientError::GeminiKeyRequired)?;
        let model = required(settings.model, ClientError::GeminiModelRequired)?;
        let thinking =
            ThinkingLevel::parse(settings.thinking_level).ok_or(ClientError::ThinkingLevel)?;
        let mut key = HeaderValue::from_str(api_key).map_err(|_| ClientError::InvalidApiKey)?;
        key.set_sensitive(true);
        Ok(Self {
            http,
            policy,
            recorder: None,
            kind: Kind::Gemini,
            base: base_url(settings.base_url, GEMINI_BASE_URL)?,
            resource: String::new(),
            region: String::new(),
            auth: Auth::Key(key),
            priority: false,
            model: model.to_owned(),
            thinking,
        })
    }

    #[must_use]
    pub fn with_recorder(mut self, recorder: SharedRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    const fn provider(&self) -> Provider {
        match self.kind {
            Kind::Vertex => Provider::Vertex,
            Kind::Gemini => Provider::GeminiApi,
        }
    }

    const fn label(&self, operation: &'static str) -> Label {
        Label {
            provider: self.provider(),
            operation,
        }
    }

    pub async fn complete(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
        operation: Option<&str>,
    ) -> Result<CompletionResult, CompleteError> {
        let built =
            request::build(request, &self.model, self.thinking, self.kind).map_err(|source| {
                CompleteError::new(CompletionResult::default(), CompleteFailure::Build(source))
            })?;
        let abandoned = Mutex::default();
        let call = Call {
            request,
            built: &built,
            body: Bytes::from(built.generation_body()),
            deadline,
            operation: analytics::operation(operation, GENERATION),
            abandoned: &abandoned,
        };
        let policy = request.attempt_policy(self.policy);
        attempt::run(policy, deadline, self.label(GENERATION), |probe| {
            self.attempt(&call, probe)
        })
        .await
        .map_err(|failed| match failed {
            Failed::Provider(error) => error,
            unfinished => {
                let streamed = abandoned
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                    .unwrap_or_else(|| Streamed::new(&built.model));
                response::interrupted(request, streamed, unfinished_provider(&unfinished))
            }
        })
    }

    pub async fn count_input_tokens(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<u64, CountError> {
        let built = request::build(request, &self.model, self.thinking, self.kind)
            .map_err(CountError::Build)?;
        let call = CountCall {
            model: &built.model,
            agentic: built.videos.has_agentic,
            body: Bytes::from(built.count_body()),
            deadline,
        };
        let total = self.count(call).await.map_err(CountError::Provider)?;
        u64::try_from(total)
            .ok()
            .filter(|total| *total > 0)
            .ok_or(CountError::Invalid)
    }

    async fn count(&self, call: CountCall<'_>) -> Result<i64, ProviderError> {
        attempt::run(
            self.policy.without_hedge(),
            call.deadline,
            self.label(COUNT_TOKENS),
            |probe| self.count_attempt(call.clone(), probe),
        )
        .await
        .map_err(|failed| match failed {
            Failed::Provider(error) => error,
            unfinished => unfinished_provider(&unfinished),
        })
    }

    async fn attempt(
        &self,
        call: &Call<'_>,
        probe: Probe,
    ) -> Result<CompletionResult, CompleteError> {
        let mut progress = DropGuard::new(
            Progress {
                meter: Meter::start(
                    self.recorder.as_ref(),
                    Observation::start(
                        self.provider(),
                        &call.built.model,
                        &self.region,
                        call.operation,
                    ),
                    probe.abandonment(),
                ),
                streamed: Streamed::new(&call.built.model),
            },
            |progress: Progress| {
                let mut guard = call
                    .abandoned
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let replace = guard.as_ref().is_none_or(|existing| {
                    progress.streamed.progress_score() > existing.progress_score()
                });
                if replace {
                    *guard = Some(progress.streamed);
                }
            },
        );
        let read = self.stream(call, &probe, &mut progress).await;
        let Progress { meter, streamed } = DropGuard::dismiss(progress);
        let mut settled = response::settle(call.request, &call.built.videos, streamed, read);
        if let Err(error) = &mut settled
            && chatbot_provider::ai::provider_status(error)
                .is_some_and(chatbot_provider::ai::StatusError::rejected)
            && !probe.refused(error)
        {
            error.result.additional_cost_unknown = true;
        }
        record_attempt(self.provider(), meter, &settled);
        settled
    }

    async fn stream(
        &self,
        call: &Call<'_>,
        probe: &Probe,
        progress: &mut Progress,
    ) -> Result<(), StreamFailure> {
        let provider = |error| StreamFailure::Provider(error);
        let url = self
            .url(
                &call.built.model,
                STREAM_METHOD,
                call.built.videos.has_agentic,
            )
            .map_err(|failure| provider(ProviderError::Request(failure)))?;
        let response = self
            .send(&url, call.body.clone(), call.deadline)
            .await
            .map_err(provider)?;
        let status = response.status().as_u16();
        probe.headers(status);
        if !response.status().is_success() {
            return Err(provider(status_failure(response).await));
        }
        let mut scanner = Scanner::new(response);
        while let Some(token) = scanner
            .next()
            .await
            .map_err(|error| provider(scan_failure(error)))?
        {
            probe.first_event();
            let chunk = stream::decode(token)
                .map_err(|failure| provider(chunk_failure(failure, status)))?;
            if let Some(chunk) = chunk {
                progress.absorb(&chunk).map_err(StreamFailure::Parse)?;
            }
        }
        Ok(())
    }

    async fn count_attempt(&self, call: CountCall<'_>, probe: Probe) -> Result<i64, ProviderError> {
        let url = self
            .url(call.model, COUNT_METHOD, call.agentic)
            .map_err(ProviderError::Request)?;
        let mut response = self.send(&url, call.body, call.deadline).await?;
        probe.headers(response.status().as_u16());
        if !response.status().is_success() {
            return Err(status_failure(response).await);
        }
        let raw = read_limited(&mut response, MAX_BODY_BYTES, Some(&probe))
            .await
            .map_err(|error| ProviderError::Request(RequestFailure::Body(error)))?;
        let decode = |_: serde_json::Error| ProviderError::Request(RequestFailure::CountBody);
        let counted: Option<JsonObject<CountBody>> =
            serde_json::from_slice(&raw).map_err(decode)?;
        Ok(counted.map_or(0, |JsonObject(counted)| counted.total_tokens.into()))
    }

    fn url(&self, model: &str, method: &str, agentic: bool) -> Result<String, RequestFailure> {
        if ["?", "&", ".."].iter().any(|banned| model.contains(banned)) {
            return Err(RequestFailure::Model);
        }
        let version = match self.kind {
            Kind::Vertex if agentic => AGENTIC_VERSION,
            Kind::Vertex => VERTEX_VERSION,
            Kind::Gemini => GEMINI_VERSION,
        };
        let path = model_path(model, self.kind);
        let resource = if path.starts_with("projects/") {
            ""
        } else {
            &self.resource
        };
        Ok(format!("{}{version}/{resource}{path}:{method}", self.base))
    }

    async fn send(
        &self,
        url: &str,
        body: Bytes,
        deadline: Instant,
    ) -> Result<Response, ProviderError> {
        let auth_headers = match &self.auth {
            Auth::Key(key) => {
                let mut headers = HeaderMap::new();
                headers.insert(HeaderName::from_static(API_KEY_HEADER), key.clone());
                headers
            }
            Auth::Tokens(tokens) => tokens.headers().await.map_err(ProviderError::Token)?,
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
        let mut builder = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .header(SERVER_TIMEOUT, timeout.max(1).to_string())
            .headers(auth_headers);
        if self.priority {
            builder = builder.header(SHARED_REQUEST_TYPE, "priority");
        }
        builder
            .body(body)
            .send()
            .await
            .map_err(|error| ProviderError::Transport(transport_error(OPERATION, &error)))
    }
}

fn required(value: &str, missing: ClientError) -> Result<&str, ClientError> {
    match value.trim() {
        "" => Err(missing),
        present => Ok(present),
    }
}

fn base_url(configured: &str, default: &str) -> Result<String, ClientError> {
    if configured.is_empty() {
        return Ok(default.to_owned());
    }
    weburl::http_endpoint(configured).map_err(|_| ClientError::BaseUrl)?;
    Ok(if configured.ends_with('/') {
        configured.to_owned()
    } else {
        format!("{configured}/")
    })
}

fn model_path(model: &str, kind: Kind) -> String {
    match kind {
        Kind::Vertex
            if ["projects/", "models/", "publishers/"]
                .iter()
                .any(|prefix| model.starts_with(prefix)) =>
        {
            model.to_owned()
        }
        Kind::Vertex => model.split_once('/').map_or_else(
            || format!("publishers/google/models/{model}"),
            |(publisher, name)| format!("publishers/{publisher}/models/{name}"),
        ),
        Kind::Gemini if model.starts_with("models/") || model.starts_with("tunedModels/") => {
            model.to_owned()
        }
        Kind::Gemini => format!("models/{model}"),
    }
}

struct Progress {
    meter: Meter,
    streamed: Streamed,
}

impl Progress {
    fn absorb(&mut self, chunk: &Chunk) -> Result<(), Invalid> {
        self.streamed.absorb(chunk)?;
        self.meter.set_usage(self.streamed.metered_usage());
        let billing = self.streamed.billing().clone();
        let searches = self.streamed.search_calls();
        self.meter.observe(|observation| {
            observation.billing = billing;
            observation.search_requests = searches;
            observation.additional_cost_unknown = searches > 0;
        });
        Ok(())
    }
}

fn unfinished_provider<E>(failed: &Failed<E>) -> ProviderError {
    match failed {
        Failed::HeaderTimeout(_) => ProviderError::Transport(TransportError::new(OPERATION, true)),
        Failed::Deadline | Failed::Provider(_) => ProviderError::Deadline(DeadlineExceeded),
    }
}

async fn status_failure(mut response: Response) -> ProviderError {
    let error = status_error(OPERATION, &response);
    let raw = read_error_body(&mut response, MAX_BODY_BYTES).await;
    api_failure(error, raw.as_deref().and_then(stream::api_error).as_ref())
}

fn api_failure(
    mut error: chatbot_provider::ai::StatusError,
    api: Option<&ApiError>,
) -> ProviderError {
    let Some(api) = api else {
        return ProviderError::Status(Box::new(error));
    };
    let http_rejected = error.status == 400;
    if let Some(code) = u16::try_from(api.code)
        .ok()
        .filter(|code| (100..=599).contains(code))
    {
        error.status = code;
    }
    error.error_type = canonical_status(&api.status);
    if http_rejected
        && api.code == 400
        && api.status == "INVALID_ARGUMENT"
        && api.message.contains(AGENTIC_REJECTION)
    {
        error.failure = Some(Failure::AgenticVideoUnsupported);
        return ProviderError::AgenticRejected(Box::new(error));
    }
    ProviderError::Status(Box::new(error))
}

fn canonical_status(status: &str) -> Option<String> {
    let valid = !status.is_empty()
        && status.len() <= 32
        && status
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'_');
    valid.then(|| status.to_owned())
}

fn chunk_failure(failure: ChunkFailure, status: u16) -> ProviderError {
    match failure {
        ChunkFailure::Api(api) => api_failure(
            chatbot_provider::ai::StatusError::new(OPERATION, status),
            Some(&api),
        ),
        other => ProviderError::Request(RequestFailure::Chunk(other)),
    }
}

fn scan_failure(error: ScanError) -> ProviderError {
    match error {
        ScanError::Transport(error) => ProviderError::Transport(transport_error(OPERATION, &error)),
        ScanError::TooLarge => ProviderError::Request(RequestFailure::StreamTooLarge),
    }
}

fn record_attempt(
    provider: Provider,
    mut meter: Meter,
    settled: &Result<CompletionResult, CompleteError>,
) {
    let result = match settled {
        Ok(result) => result,
        Err(error) => error.result.as_ref(),
    };
    meter.observe(|observation| {
        observation.search_requests = result.web_search_calls;
        observation.additional_cost_unknown = result.additional_cost_unknown;
        observation.billing = result.billing.clone();
    });
    meter.set_usage(response::analytics_usage(
        &result.usage,
        result.usage_reported,
    ));
    tracing::info!(
        provider = provider.as_str(),
        model = %result.model,
        usage_reported = result.usage_reported,
        prompt_tokens = result.usage.input,
        candidates_tokens = result.usage.output,
        thoughts_tokens = result.usage.reasoning_output,
        tool_use_prompt_tokens = result.usage.tool_use_input,
        cached_tokens = result.usage.cached_input,
        total_tokens = result.usage.total,
        web_search_calls = result.web_search_calls,
        "llm_attempt_usage"
    );
    meter.finish(outcome(settled));
}

impl Generator for Client {
    fn generate<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
        operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async move {
            self.complete(request, deadline, operation)
                .await
                .map_err(|mut error| {
                    let result = std::mem::take(&mut *error.result);
                    GenerationError::new(result, error)
                })
        })
    }

    fn input_token_counter(&self) -> Option<&dyn InputTokenCounter> {
        Some(self)
    }

    fn video_estimator(&self) -> Option<&dyn VideoEstimator> {
        Some(self)
    }

    fn supports_video_input(&self) -> bool {
        true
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

impl VideoEstimator for Client {
    fn estimate_video_durations<'a>(
        &'a self,
        request: &'a CompletionRequest,
        deadline: Instant,
    ) -> Estimating<'a> {
        Box::pin(async move {
            Self::estimate_video_durations(self, request, deadline)
                .await
                .map_err(BoxError::from)
        })
    }
}
