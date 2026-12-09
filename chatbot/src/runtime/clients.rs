use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iris_client::{BaseUrlDialGuard, DialGuardOptions, TransportKind};

use super::error::StageError;
use crate::ai::attempt::Policy;
use crate::ai::{Generator, transport};
use crate::bot::stock::{CardGenerator, Renderer, Resolver, SnapshotBuilder};
use crate::config::{ChatProvider, Config, ImageProvider, WebSearch as SearchMode};
use crate::integrations::hangang::{self, CommentPicker, Reporter};
use crate::integrations::tossinvest;
use crate::platform::analytics::Recorder;
use crate::platform::observability::labels::{GuardDecision, GuardEvaluation, GuardSource};
use crate::platform::observability::{Event, Metrics};
use crate::platform::promptguard::{self, Decision, EvaluationEvent, Guard, Source};
use crate::websearch::anthropicmessages;
use crate::{claude, openaicompat, vertexai};

const IRIS_DIAL_GUARD: DialGuardOptions = DialGuardOptions::new()
    .with_ttl(Duration::from_mins(1))
    .with_resolve_timeout(Duration::from_secs(5));
pub const CREDENTIALS_ENV: &str = "GOOGLE_APPLICATION_CREDENTIALS";

pub(super) fn vertex_credentials(
    path: Option<PathBuf>,
) -> Result<vertexai::Credentials, StageError> {
    let path = path.ok_or_else(|| StageError::leaf(format!("{CREDENTIALS_ENV} is required")))?;
    vertexai::Credentials::read(&path).map_err(StageError::transparent)
}

pub type StockCards = CardGenerator<Resolver<Arc<tossinvest::Client>>, Arc<tossinvest::Client>>;

#[derive(Clone)]
pub enum WebSearch {
    Disabled,
    Native,
    Grounded(Arc<anthropicmessages::Client>),
}

#[derive(Clone)]
pub struct Clients {
    pub guard: Arc<Guard>,
    pub openai: Option<Arc<openaicompat::Client>>,
    pub image_grounding: Option<Arc<openaicompat::Client>>,
    pub gemini_image: Option<Arc<vertexai::Client>>,
    pub generator: Arc<dyn Generator>,
    pub web_search: WebSearch,
    pub iris: Arc<iris_client::Client>,
    pub hangang: Arc<Reporter>,
    pub stock: Option<Arc<StockCards>>,
}

pub(super) struct Inputs<'a> {
    pub config: &'a Config,
    pub metrics: &'a Arc<Metrics>,
    pub recorder: Arc<dyn Recorder>,
    pub credentials: Option<PathBuf>,
}

struct Ai<'a> {
    config: &'a Config,
    http: reqwest::Client,
    policy: Policy,
    recorder: Arc<dyn Recorder>,
}

impl Clients {
    pub(super) async fn build(inputs: Inputs<'_>) -> Result<Self, StageError> {
        let config = inputs.config;
        let guard = guard(config, inputs.metrics)
            .map_err(|error| StageError::wrap("build prompt guard", error))?;
        let ai = Ai::new(config, inputs.metrics, Arc::clone(&inputs.recorder))?;
        let openai = ai.openai()?;
        let tokens = ai.vertex_tokens(inputs.credentials)?;
        let generator = ai
            .generator(openai.as_ref(), tokens.as_ref())
            .map_err(|error| {
                StageError::wrap(
                    "build chat generator",
                    StageError::wrap("select chat generator", error),
                )
            })?;
        let web_search = ai
            .web_search(openai.as_deref())
            .map_err(|error| StageError::wrap("build web search", error))?;
        let stock = stock(config).map_err(|error| StageError::wrap("build stock cards", error))?;
        let hangang =
            reporter(config).map_err(|error| StageError::wrap("build hangang reporter", error))?;
        let image_grounding = ai.image_grounding()?;
        let gemini_image = ai.gemini_image(tokens.as_ref())?;
        let iris = iris(config)
            .await
            .map_err(|error| StageError::wrap("build iris client", error))?;
        Ok(Self {
            guard: Arc::new(guard),
            image_grounding,
            gemini_image,
            openai,
            generator,
            web_search,
            iris: Arc::new(iris),
            hangang: Arc::new(hangang),
            stock,
        })
    }
}

impl<'a> Ai<'a> {
    fn new(
        config: &'a Config,
        metrics: &Arc<Metrics>,
        recorder: Arc<dyn Recorder>,
    ) -> Result<Self, StageError> {
        let settings = &config.ai;
        let max_idle = usize::try_from(settings.max_idle_conns_per_host).unwrap_or(usize::MAX);
        let http = transport::client(settings.dial_timeout, settings.idle_conn_timeout, max_idle)
            .map_err(|error| StageError::wrap("build AI transport", error))?;
        let policy = settings
            .attempt_policy()
            .ok_or_else(|| StageError::leaf("AI_MAX_ATTEMPTS must be between 1 and 5"))?;
        let observer: &'static Arc<Metrics> = Box::leak(Box::new(Arc::clone(metrics)));
        let policy = policy.observed_by(&**observer);
        Ok(Self {
            config,
            http,
            policy,
            recorder,
        })
    }

    fn openai_client(
        &self,
        model: &str,
        header_timeout: Option<Duration>,
    ) -> Result<openaicompat::Client, openaicompat::SettingsError> {
        let mut policy = self.policy;
        if let Some(header_timeout) = header_timeout {
            policy.header_timeout = header_timeout;
        }
        let settings = openaicompat::Settings {
            provider: openaicompat::Provider::OpenAiResponses,
            base_url: openaicompat::OPENAI_BASE_URL,
            api_key: self.config.ai.openai_api_key.expose(),
            model,
            reasoning_effort: &self.config.ai.reasoning_effort,
            policy,
            breaker: self.config.ai.breaker,
        };
        openaicompat::Client::new(
            &settings,
            self.http.clone(),
            Some(Arc::clone(&self.recorder)),
        )
    }

    fn openai(&self) -> Result<Option<Arc<openaicompat::Client>>, StageError> {
        if !self.config.requires_openai_client() {
            return Ok(None);
        }
        let model = if matches!(self.config.chat.provider, ChatProvider::OpenAi) {
            &self.config.ai.chat_model
        } else {
            &self.config.image.generation_model
        };
        self.openai_client(model, None)
            .map(|client| Some(Arc::new(client)))
            .map_err(|error| {
                StageError::wrap(
                    "build OpenAI client",
                    StageError::wrap("create OpenAI client", error),
                )
            })
    }

    fn image_grounding(&self) -> Result<Option<Arc<openaicompat::Client>>, StageError> {
        if !self.config.workers.draw.enabled || self.config.image.provider != ImageProvider::OpenAi
        {
            return Ok(None);
        }
        let image = &self.config.image;
        self.openai_client(
            &image.generation_model,
            Some(image.grounding_header_timeout),
        )
        .map(|client| Some(Arc::new(client)))
        .map_err(|error| StageError::wrap("create OpenAI image grounding client", error))
    }

    fn gemini_image(
        &self,
        tokens: Option<&Arc<vertexai::Tokens>>,
    ) -> Result<Option<Arc<vertexai::Client>>, StageError> {
        if !self.config.workers.draw.enabled {
            return Ok(None);
        }
        let recorder = Arc::clone(&self.recorder);
        let model = self.config.image.generation_model.as_str();
        let client = match self.config.image.provider {
            ImageProvider::OpenAi => return Ok(None),
            ImageProvider::Gemini => vertexai::Client::gemini(
                vertexai::GeminiSettings::for_image(&self.config.chat.gemini, model),
                self.http.clone(),
                self.policy,
            )
            .map_err(|error| StageError::wrap("create gemini image client", error))?,
            ImageProvider::Vertex => {
                let tokens = tokens
                    .ok_or_else(|| StageError::leaf(format!("{CREDENTIALS_ENV} is required")))
                    .map_err(|error| StageError::wrap("create vertex image client", error))?;
                vertexai::Client::vertex(
                    vertexai::VertexSettings::for_image(&self.config.chat.vertex, model),
                    self.http.clone(),
                    self.policy,
                    Arc::clone(tokens),
                )
                .map_err(|error| StageError::wrap("create vertex image client", error))?
            }
        };
        Ok(Some(Arc::new(client.with_recorder(recorder))))
    }

    fn vertex_tokens(
        &self,
        credentials: Option<PathBuf>,
    ) -> Result<Option<Arc<vertexai::Tokens>>, StageError> {
        if !self.config.requires_vertex_credentials() {
            return Ok(None);
        }
        let for_chat = matches!(self.config.chat.provider, ChatProvider::Vertex);
        let path = credentials.ok_or_else(|| {
            wrap_vertex_error(
                for_chat,
                StageError::leaf(format!("{CREDENTIALS_ENV} is required")),
            )
        })?;
        let credentials = vertexai::Credentials::read(&path)
            .map_err(|error| wrap_vertex_error(for_chat, error))?;
        Ok(Some(Arc::new(vertexai::Tokens::new(credentials))))
    }

    fn generator(
        &self,
        openai: Option<&Arc<openaicompat::Client>>,
        tokens: Option<&Arc<vertexai::Tokens>>,
    ) -> Result<Arc<dyn Generator>, StageError> {
        let chat = &self.config.chat;
        let model = self.config.ai.chat_model.as_str();
        let recorder = Arc::clone(&self.recorder);
        Ok(match chat.provider {
            ChatProvider::OpenAi => {
                let client =
                    openai.ok_or_else(|| StageError::leaf("OpenAI chat client is required"))?;
                Arc::clone(client) as Arc<dyn Generator>
            }
            ChatProvider::DeepSeek => Arc::new(self.deepseek()?),
            ChatProvider::Vertex => Arc::new(self.vertex(tokens)?.with_recorder(recorder)),
            ChatProvider::Anthropic => Arc::new(
                claude::Client::new(
                    claude::Settings::new(&chat.anthropic, model),
                    self.http.clone(),
                    self.policy,
                )
                .map_err(|error| StageError::wrap("create claude generator", error))?
                .with_recorder(recorder),
            ),
            ChatProvider::Gemini => Arc::new(
                vertexai::Client::gemini(
                    vertexai::GeminiSettings::new(&chat.gemini, model),
                    self.http.clone(),
                    self.policy,
                )
                .map_err(|error| StageError::wrap("create gemini api generator", error))?
                .with_recorder(recorder),
            ),
        })
    }

    fn deepseek(&self) -> Result<openaicompat::Client, StageError> {
        let settings = openaicompat::Settings {
            provider: openaicompat::Provider::DeepSeekChatCompletions,
            base_url: openaicompat::DEEPSEEK_BASE_URL,
            api_key: self.config.ai.deepseek_api_key.expose(),
            model: &self.config.ai.chat_model,
            reasoning_effort: &self.config.ai.reasoning_effort,
            policy: self.policy,
            breaker: self.config.ai.breaker,
        };
        openaicompat::Client::new(
            &settings,
            self.http.clone(),
            Some(Arc::clone(&self.recorder)),
        )
        .map_err(|error| StageError::wrap("create DeepSeek chat client", error))
    }

    fn vertex(
        &self,
        tokens: Option<&Arc<vertexai::Tokens>>,
    ) -> Result<vertexai::Client, StageError> {
        let tokens = tokens
            .ok_or_else(|| StageError::leaf(format!("{CREDENTIALS_ENV} is required")))
            .map_err(|error| StageError::wrap("create native vertex ai generator", error))?;
        let settings =
            vertexai::VertexSettings::new(&self.config.chat.vertex, &self.config.ai.chat_model);
        vertexai::Client::vertex(settings, self.http.clone(), self.policy, Arc::clone(tokens))
            .map_err(|error| StageError::wrap("create native vertex ai generator", error))
    }

    fn web_search(&self, openai: Option<&openaicompat::Client>) -> Result<WebSearch, StageError> {
        let provider = self.config.chat.provider;
        match &self.config.web_search {
            SearchMode::Disabled => Ok(WebSearch::Disabled),
            SearchMode::Native if provider.has_builtin_search_tool() => Ok(WebSearch::Native),
            SearchMode::Native if provider.rejects_native_web_search() => {
                Err(StageError::leaf(format!(
                    "{} requires disabled or anthropic_messages web search",
                    provider.as_str()
                )))
            }
            SearchMode::Native => openai
                .filter(|client| client.supports_native_web_search())
                .map(|_| WebSearch::Native)
                .ok_or_else(|| StageError::leaf("provider lacks native web search")),
            SearchMode::AnthropicMessages(search) => {
                let settings = anthropicmessages::Settings::from(search);
                anthropicmessages::Client::new(settings, self.http.clone(), self.policy)
                    .map(|client| {
                        WebSearch::Grounded(Arc::new(
                            client.with_recorder(Arc::clone(&self.recorder)),
                        ))
                    })
                    .map_err(|error| StageError::wrap("create anthropic messages grounder", error))
            }
        }
    }
}

fn wrap_vertex_error<E: std::error::Error + Send + Sync + 'static>(
    for_chat: bool,
    error: E,
) -> StageError {
    if for_chat {
        StageError::wrap(
            "build chat generator",
            StageError::wrap(
                "select chat generator",
                StageError::wrap("create native vertex ai generator", error),
            ),
        )
    } else {
        StageError::wrap("create vertex image client", error)
    }
}

fn guard(config: &Config, metrics: &Arc<Metrics>) -> Result<Guard, StageError> {
    let settings = &config.guard;
    let metrics = Arc::clone(metrics);
    let guard = Guard::new(promptguard::Config {
        enabled: settings.enabled,
        rulepacks_dir: settings
            .rulepacks_dir
            .as_ref()
            .map_or_else(String::new, |dir| dir.to_string_lossy().into_owned()),
        use_embedded_defaults: true,
        cache_max_size: settings.cache_size,
        cache_ttl: settings.cache_ttl,
        max_input_bytes: 0,
        on_evaluation: Some(Arc::new(move |event: &EvaluationEvent| {
            observe(&metrics, event);
        })),
    })
    .map_err(|error| StageError::wrap("create guard", error))?;
    if settings.enabled {
        let digest = guard.policy_digest();
        if digest.is_empty() {
            return Err(StageError::leaf(
                "create guard: empty effective policy digest",
            ));
        }
        tracing::info!(policy_digest = digest, "prompt_guard_policy_loaded");
    }
    Ok(guard)
}

fn observe(metrics: &Metrics, event: &EvaluationEvent) {
    if event.decision == Decision::Review {
        metrics.count(Event::GuardReview);
    }
    let Some(source) = event.source else {
        return;
    };
    metrics.observe_guard_evaluation(GuardEvaluation {
        source: guard_source(source),
        decision: match event.decision {
            Decision::Allow => GuardDecision::Allow,
            Decision::Review => GuardDecision::Review,
            Decision::Block => GuardDecision::Block,
        },
        cache_hit: event.cache_hit,
    });
}

const fn guard_source(source: Source) -> GuardSource {
    match source {
        Source::UserPrompt => GuardSource::UserPrompt,
        Source::PromptBundle => GuardSource::PromptBundle,
        Source::SessionPatch => GuardSource::SessionPatch,
        Source::SessionContext => GuardSource::SessionContext,
        Source::ChatLog => GuardSource::ChatLog,
        Source::WebSearchResult => GuardSource::WebSearchResult,
        Source::ImagePrompt => GuardSource::ImagePrompt,
    }
}

fn stock(config: &Config) -> Result<Option<Arc<StockCards>>, StageError> {
    let Some(credentials) = &config.toss_invest else {
        return Ok(None);
    };
    let client = tossinvest::Client::new(
        credentials.client_id.expose(),
        credentials.client_secret.expose(),
        &tossinvest::ClientOptions::default(),
    )
    .map_err(|error| StageError::wrap("create Toss Invest client", error))?;
    let client = Arc::new(client);
    let resolver = Resolver::new(Arc::clone(&client))
        .map_err(|error| StageError::wrap("create stock resolver", error))?;
    let renderer =
        Renderer::new().map_err(|error| StageError::wrap("create stock renderer", error))?;
    let builder = SnapshotBuilder::new(resolver, client);
    Ok(Some(Arc::new(CardGenerator::new(builder, renderer))))
}

async fn iris(config: &Config) -> Result<iris_client::Client, StageError> {
    let settings = &config.iris.client;
    let base_url = settings.base_url.trim();
    let mut builder = iris_client::Client::builder()
        .base_url(base_url)
        .bot_token(settings.bot_token.expose().trim())
        .transport(settings.transport)
        .h3_server_name(&settings.h3_server_name)
        .timeout(settings.timeout);
    if let Some(path) = &settings.h3_ca_file {
        builder = builder.h3_ca_cert_file(path);
    }
    if !base_url.is_empty() && settings.transport != TransportKind::Http1 {
        let guard = BaseUrlDialGuard::new(base_url, IRIS_DIAL_GUARD)
            .await
            .map_err(|error| {
                StageError::wrap(
                    "build iris client options",
                    StageError::wrap("build Iris H3 dial guard option", error),
                )
            })?;
        builder = builder.h3_dial_guard(guard);
    }
    builder
        .build()
        .map_err(|error| StageError::wrap("create iris client", error))
}

fn reporter(config: &Config) -> Result<Reporter, StageError> {
    let settings = &config.hangang;
    let comments = CommentPicker::load(&settings.comments_path)
        .map_err(|error| StageError::wrap("load hangang comments", error))?;
    let client = hangang::Client::new(&settings.api_url, settings.api_timeout)
        .map_err(|error| StageError::wrap("create hangang client", error))?;
    Ok(Reporter::new(client, Some(comments)))
}
