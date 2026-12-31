mod echo;
mod error;
mod request;
mod response;
mod schema;
mod stream;
#[cfg(test)]
mod tests;

use std::mem::{self, DropGuard};
use std::num::NonZeroUsize;
use std::sync::{Mutex, PoisonError};

use chatbot_observability::analytics::{self, Observation, Provider};
use chatbot_platform::weburl;
use hyper::body::Bytes;
use reqwest::Response;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::Value;
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroizing;

use chatbot_provider::ai::DeadlineExceeded;
use chatbot_provider::ai::attempt::{self, Failed, Label, Policy, Probe};
use chatbot_provider::ai::exchange::{
    BodyError, EventStream, Meter, SharedRecorder, StreamError, StreamLimits, media, outcome,
    read_error_body, read_limited, status_error, transport_error,
};
use chatbot_provider::ai::{
    BoxError, CompletionRequest, CompletionResult, Counting, Generation, GenerationError,
    Generator, InputTokenCounter, StatusError, TransportError,
};
use chatbot_provider::config::Anthropic;
use stream::{Message, StreamFailure};

pub use error::{
    ClientError, CompleteError, CompleteFailure, CountError, ProviderError, RequestFailure,
};
pub use request::{BuildError, Effort, EffortError};
pub use response::Invalid;
pub use schema::SchemaError;
pub use stream::AccumulateError;

const OPERATION: &str = "claude";
const ANTHROPIC_VERSION: &str = "2026-10-21";
const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const GENERATION: &str = "generation";
const COUNT_TOKENS: &str = "count_tokens";
const MAX_PAUSE_CONTINUATIONS: usize = 5;
const MAX_BODY_BYTES: usize = 1 << 20;
const STREAM_LIMITS: StreamLimits = StreamLimits {
    total_bytes: 64 << 20,
    event_bytes: NonZeroUsize::new(8 << 20).expect("non-zero"),
};

#[derive(Clone, Copy)]
pub struct Settings<'a> {
    pub base_url: &'a str,
    pub api_key: &'a str,
    pub workspace_id: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
}

impl<'a> Settings<'a> {
    pub fn new(config: &'a Anthropic, model: &'a str) -> Self {
        Self {
            base_url: "",
            api_key: config.api_key.expose(),
            workspace_id: &config.workspace_id,
            model,
            effort: &config.effort,
        }
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    policy: Policy,
    recorder: Option<SharedRecorder>,
    messages_url: Url,
    count_url: Url,
    authorization: HeaderValue,
    workspace_id: Option<HeaderValue>,
    model: String,
    effort: Effort,
}

struct Call<'a> {
    request: &'a CompletionRequest,
    params: &'a request::Params,
    body: Bytes,
    turn: Option<&'a Message>,
    last: bool,
    operation: &'a str,
    abandoned: &'a Mutex<Message>,
}

enum Step {
    Done(Box<CompletionResult>, Option<i64>),
    Paused(Message),
}

impl Client {
    pub fn new(
        settings: Settings<'_>,
        http: reqwest::Client,
        policy: Policy,
    ) -> Result<Self, ClientError> {
        let api_key = settings.api_key.trim();
        if api_key.is_empty() {
            return Err(ClientError::EmptyApiKey);
        }
        let model = settings.model.trim();
        if model.is_empty() {
            return Err(ClientError::EmptyModel);
        }
        let effort = Effort::parse(settings.effort).map_err(ClientError::Effort)?;
        let mut raw_auth = Zeroizing::new(String::with_capacity("Bearer ".len() + api_key.len()));
        raw_auth.push_str("Bearer ");
        raw_auth.push_str(api_key);
        let mut authorization =
            HeaderValue::from_str(&raw_auth).map_err(|_| ClientError::InvalidApiKey)?;
        authorization.set_sensitive(true);
        let workspace_id = match settings.workspace_id.trim() {
            "" => None,
            id => Some(HeaderValue::from_str(id).map_err(|_| ClientError::InvalidWorkspaceId)?),
        };
        let (messages_url, count_url) = endpoints(settings.base_url)?;
        Ok(Self {
            http,
            policy,
            recorder: None,
            messages_url,
            count_url,
            authorization,
            workspace_id,
            model: model.to_owned(),
            effort,
        })
    }

    #[must_use]
    pub fn with_recorder(mut self, recorder: SharedRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    pub async fn complete(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
        operation: Option<&str>,
    ) -> Result<CompletionResult, CompleteError> {
        let mut params = request::build(request, &self.model, self.effort).map_err(|source| {
            CompleteError::new(CompletionResult::default(), CompleteFailure::Build(source))
        })?;
        let operation = analytics::operation(operation, GENERATION);
        let label = Label {
            provider: Provider::Anthropic,
            operation: GENERATION,
        };
        let mut turn: Option<Message> = None;
        let mut continuation = 0;
        loop {
            let abandoned = Mutex::default();
            let call = Call {
                request,
                params: &params,
                body: Bytes::from(request::generation_body(&params)),
                turn: turn.as_ref(),
                last: continuation == MAX_PAUSE_CONTINUATIONS,
                operation,
                abandoned: &abandoned,
            };
            let mut step = attempt::run(
                request.attempt_policy(self.policy.clone()),
                deadline,
                label,
                |probe| self.attempt(&call, probe),
            )
            .await
            .map_err(|failed| unfinished(failed, call.turn, &take(&abandoned), &params.model))?;
            if turn.is_some() {
                self.account_continuation(&params, &mut step, deadline)
                    .await;
            }
            match step {
                Step::Done(result, _) => return Ok(*result),
                Step::Paused(message) => {
                    params.messages.push(echo::message(&message));
                    turn = Some(response::merge(turn.as_ref(), &message));
                    continuation += 1;
                }
            }
        }
    }

    pub async fn count_input_tokens(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<u64, CountError> {
        let params =
            request::build(request, &self.model, self.effort).map_err(CountError::Build)?;
        self.count_params(&params, deadline).await
    }

    async fn count_params(
        &self,
        params: &request::Params,
        deadline: Instant,
    ) -> Result<u64, CountError> {
        let body = Bytes::from(request::count_body(params));
        let label = Label {
            provider: Provider::Anthropic,
            operation: COUNT_TOKENS,
        };
        attempt::run(
            self.policy.clone().without_hedge(),
            deadline,
            label,
            |probe| self.count(body.clone(), probe),
        )
        .await
        .map_err(|failed| match failed {
            Failed::Provider(error) => error,
            Failed::HeaderTimeout(_) => CountError::Provider(timed_out()),
            Failed::Deadline => CountError::Provider(ProviderError::Deadline(DeadlineExceeded)),
        })
    }

    async fn account_continuation(
        &self,
        params: &request::Params,
        step: &mut Step,
        deadline: Instant,
    ) {
        let included = match step {
            Step::Done(_, Some(included)) => *included,
            Step::Paused(message) if !message.usage.input_reported => {
                response::total_input(&message.usage)
            }
            Step::Done(_, None) | Step::Paused(_) => return,
        };
        let now = Instant::now();
        let budget = deadline.saturating_duration_since(now) / 2;
        if budget.is_zero() {
            return;
        }
        let Ok(counted) = self.count_params(params, now + budget).await else {
            tracing::warn!("claude_continuation_input_count_unavailable");
            return;
        };
        let additional = i64::try_from(counted)
            .unwrap_or(i64::MAX)
            .saturating_sub(included)
            .max(0);
        match step {
            Step::Done(result, _) => {
                result.usage.input = result.usage.input.saturating_add(additional);
                result.usage.total = result.usage.total.saturating_add(additional);
            }
            Step::Paused(message) => {
                message.usage.input = message.usage.input.saturating_add(additional);
            }
        }
    }

    async fn attempt(&self, call: &Call<'_>, probe: Probe) -> Result<Step, CompleteError> {
        let model = call.params.model.as_str();
        let mut progress = DropGuard::new(
            Progress {
                meter: Meter::start(
                    self.recorder.as_ref(),
                    Observation::start(Provider::Anthropic, model, "", call.operation),
                    probe.abandonment(),
                ),
                message: Message::default(),
            },
            |progress: Progress| keep(call.abandoned, progress.message),
        );
        let streamed = self.stream(call.body.clone(), &probe, &mut progress).await;
        let mut progress = DropGuard::dismiss(progress);
        progress.record();
        let Progress { meter, message } = progress;
        trace_attempt(model, &message);
        let step = settle(call, message, streamed);
        meter.finish(outcome(&step));
        step
    }

    async fn stream(
        &self,
        body: Bytes,
        probe: &Probe,
        progress: &mut Progress,
    ) -> Result<(), CompleteFailure> {
        let response = self
            .send(&self.messages_url, body)
            .await
            .map_err(CompleteFailure::Stream)?;
        let status = response.status().as_u16();
        probe.headers(status);
        if !response.status().is_success() {
            return Err(CompleteFailure::Stream(status_failure(response).await));
        }
        let request_id = header_text(&response, "request-id");
        let mut events = EventStream::new(response, STREAM_LIMITS).dropping_tail();
        stream::read(&mut events, progress, probe)
            .await
            .map_err(|failure| stream_failure(failure, status, request_id))
    }

    async fn count(&self, body: Bytes, probe: Probe) -> Result<u64, CountError> {
        let mut response = self
            .send(&self.count_url, body)
            .await
            .map_err(CountError::Provider)?;
        probe.headers(response.status().as_u16());
        if !response.status().is_success() {
            return Err(CountError::Provider(status_failure(response).await));
        }
        if !media::is_json(
            header_text(&response, "content-type")
                .as_deref()
                .unwrap_or_default(),
        ) {
            return Err(CountError::Provider(ProviderError::Request(
                RequestFailure::NotJson,
            )));
        }
        let raw = read_limited(&mut response, MAX_BODY_BYTES, Some(&probe))
            .await
            .map_err(|error| CountError::Provider(body_failure(error)))?;
        let counted: Value = serde_json::from_slice(&raw)
            .map_err(|_| CountError::Provider(ProviderError::Request(RequestFailure::CountBody)))?;
        if counted.is_null() {
            return Err(CountError::InvalidCount);
        }
        let tokens = counted
            .get("input_tokens")
            .and_then(stream::lenient_integer)
            .ok_or(CountError::InvalidCount)?;
        u64::try_from(tokens).map_err(|_| CountError::InvalidCount)
    }

    async fn send(&self, url: &Url, body: Bytes) -> Result<Response, ProviderError> {
        let mut builder = self
            .http
            .post(url.clone())
            .header(ACCEPT, "application/json")
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header(AUTHORIZATION, self.authorization.clone())
            .header(CONTENT_TYPE, "application/json");
        if let Some(workspace_id) = &self.workspace_id {
            builder = builder.header("anthropic-workspace-id", workspace_id.clone());
        }
        builder
            .body(body)
            .send()
            .await
            .map_err(|error| ProviderError::Transport(transport_error(OPERATION, &error)))
    }
}

struct Progress {
    meter: Meter,
    message: Message,
}

impl Progress {
    fn record(&mut self) {
        let searches = self.message.usage.web_search_requests;
        self.meter.observe(|observation| {
            observation.search_requests = searches;
            observation.additional_cost_unknown = searches > 0;
        });
        self.meter
            .set_usage(response::analytics_usage(&self.message.usage));
    }
}

fn endpoints(raw: &str) -> Result<(Url, Url), ClientError> {
    let trimmed = raw.trim();
    let base = match trimmed {
        "" => DEFAULT_BASE_URL,
        configured => configured.trim_end_matches('/'),
    };
    let endpoint = |path: &str| {
        weburl::http_endpoint(&format!("{base}{path}")).map_err(|_| ClientError::BaseUrl)
    };
    Ok((
        endpoint("/v1/messages")?,
        endpoint("/v1/messages/count_tokens")?,
    ))
}

fn settle(
    call: &Call<'_>,
    message: Message,
    streamed: Result<(), CompleteFailure>,
) -> Result<Step, CompleteError> {
    let model = call.params.model.as_str();
    if let Err(failure) = streamed {
        let merged = response::merge(call.turn, &message);
        let mut partial = response::partial(&merged, model);
        if call.turn.is_some() && !partial.usage_reported {
            partial.additional_cost_unknown = true;
        }
        return Err(CompleteError::new(partial, failure));
    }
    if response::paused(&message) && !call.last {
        return Ok(Step::Paused(message));
    }
    let merged = response::merge(call.turn, &message);
    match response::complete(call.request, &merged, model) {
        (result, None) => {
            let missing =
                (!message.usage.input_reported).then(|| response::total_input(&message.usage));
            Ok(Step::Done(Box::new(result), missing))
        }
        (result, Some(invalid)) => Err(CompleteError::new(
            result,
            CompleteFailure::Validate(invalid),
        )),
    }
}

fn trace_attempt(model: &str, message: &Message) {
    let usage = &message.usage;
    tracing::info!(
        provider = Provider::Anthropic.as_str(),
        model,
        stop_reason = message.stop_reason.as_str(),
        input_tokens = usage.input,
        output_tokens = usage.output,
        thinking_tokens = usage.thinking,
        cache_read_tokens = usage.cache_read,
        cache_write_tokens = usage.cache_creation,
        web_search_requests = usage.web_search_requests,
        "llm_attempt_usage"
    );
}

fn timed_out() -> ProviderError {
    ProviderError::Transport(TransportError::new(OPERATION, true))
}

fn message_score(message: &Message) -> (u8, i64, i64, usize, bool) {
    let usage = &message.usage;
    let reported = u8::from(usage.input_reported) + u8::from(usage.output_reported);
    let tokens = response::total_input(usage)
        .saturating_add(usage.output)
        .saturating_add(usage.thinking);
    (
        reported,
        tokens,
        usage.web_search_requests,
        message.content.len(),
        !message.model.is_empty(),
    )
}

fn keep(slot: &Mutex<Message>, message: Message) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if message_score(&message) > message_score(&guard) {
        *guard = message;
    }
}

fn take(slot: &Mutex<Message>) -> Message {
    mem::take(&mut *slot.lock().unwrap_or_else(PoisonError::into_inner))
}

fn unfinished(
    failed: Failed<CompleteError>,
    turn: Option<&Message>,
    abandoned: &Message,
    model: &str,
) -> CompleteError {
    let failure = match failed {
        Failed::Provider(error) => return error,
        Failed::HeaderTimeout(_) => timed_out(),
        Failed::Deadline => ProviderError::Deadline(DeadlineExceeded),
    };
    let partial = response::partial(&response::merge(turn, abandoned), model);
    CompleteError::new(partial, CompleteFailure::Stream(failure))
}

fn header_text(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn error_type(value: &Value) -> Option<String> {
    value
        .get("error")
        .and_then(|error| error.get("type"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

async fn status_failure(mut response: Response) -> ProviderError {
    let mut error = status_error(OPERATION, &response);
    error.request_id = header_text(&response, "request-id");
    if let Some(raw) = read_error_body(&mut response, MAX_BODY_BYTES).await
        && let Ok(body) = serde_json::from_slice::<Value>(&raw)
    {
        error.error_type = error_type(&body);
    }
    ProviderError::Status(Box::new(error))
}

fn body_failure(error: BodyError) -> ProviderError {
    match error {
        BodyError::Transport(error) => ProviderError::Transport(transport_error(OPERATION, &error)),
        BodyError::TooLarge => ProviderError::Request(RequestFailure::Body(BodyError::TooLarge)),
    }
}

fn stream_failure(
    failure: StreamFailure,
    status: u16,
    request_id: Option<String>,
) -> CompleteFailure {
    let provider = match failure {
        StreamFailure::Accumulate(error) => return CompleteFailure::Accumulate(error),
        StreamFailure::Stream(StreamError::Transport(error)) => {
            ProviderError::Transport(transport_error(OPERATION, &error))
        }
        StreamFailure::Stream(error) => ProviderError::Request(RequestFailure::Stream(error)),
        StreamFailure::Event => ProviderError::Request(RequestFailure::Event),
        StreamFailure::ErrorEvent(data) => error_event(&data, status, request_id),
    };
    CompleteFailure::Stream(provider)
}

fn error_event(data: &[u8], status: u16, request_id: Option<String>) -> ProviderError {
    let error_type = serde_json::from_slice::<Value>(data)
        .ok()
        .and_then(|body| error_type(&body));
    ProviderError::Status(Box::new(StatusError {
        error_type,
        request_id,
        ..StatusError::new(OPERATION, status)
    }))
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
                    let result = mem::take(&mut *error.result);
                    GenerationError::new(result, error)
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
