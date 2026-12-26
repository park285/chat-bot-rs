use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use chatbot_commands::adminchat;
use chatbot_commands::answer;
use chatbot_commands::chatstats::{JobLimits, Summarizer, SummaryCursors};
use chatbot_commands::image::observed;
use chatbot_commands::question::{self, Policy, Retention, SaturationObserver};
use chatbot_commands::sessioncmd::{self, Limits};
use chatbot_emoticon::Emoticons;
use chatbot_features::abuse::StateTracker;
use chatbot_features::questionhelp::{DEFAULT_WINDOW, Help, Limiter};
use chatbot_guard::promptguard::BlockingGuard;
use chatbot_media::ImageDownloader;
use chatbot_media::profile::{NicknameProjection, Roster};
use chatbot_mentioninbox::AccessPolicy;
use chatbot_observability::health::{Dependencies, Probes};
use chatbot_provider::config::Config;
use chatbot_provider::websearch::Grounder;
use chatbot_quota::Enforcer;
use chatbot_quota::usage;
use chatbot_service::access::AccessLists;
use chatbot_service::assembly::{self as service, Extras, MentionInbox, Parts, Service};
use chatbot_service::core::{Stores, Wiring};
use chatbot_service::options::Options;
use chatbot_session::{Catalog as SessionCatalog, CompactionSettings, MemoryOptions, MetadataRepo};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::userprefs;
use chatbot_valkey::ttlwindow::ValkeyStore;
use serde_json::{Map, Value};

use super::Bot;
use super::loaded::Loaded;
use crate::app::Origin;
use crate::runtime::error::StageError;
use crate::runtime::{Assets, Clients, WebSearch};

const GUARD_PERMIT_WAIT: Duration = Duration::from_secs(10);

pub(super) struct Builder<'a> {
    foundation: &'a super::Foundation,
    clients: &'a Clients,
    guard: BlockingGuard,
}

fn created<E: std::error::Error + Send + Sync + 'static>(error: E) -> StageError {
    StageError::wrap(
        "build bot core",
        StageError::wrap("create bot service", error),
    )
}

impl<'a> Builder<'a> {
    pub(super) fn new(foundation: &'a super::Foundation, clients: &'a Clients) -> Self {
        let concurrency = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
        let guard = BlockingGuard::new(Arc::clone(&clients.guard), concurrency, GUARD_PERMIT_WAIT);
        Self {
            foundation,
            clients,
            guard,
        }
    }

    pub(super) fn config(&self) -> &Config {
        &self.foundation.config
    }

    pub(super) const fn clients(&self) -> &Clients {
        self.clients
    }

    pub(super) const fn assets(&self) -> &Assets {
        &self.foundation.assets
    }

    pub(super) const fn guard(&self) -> &BlockingGuard {
        &self.guard
    }

    fn db(&self) -> Arc<StateDb> {
        Arc::clone(&self.foundation.db)
    }

    pub(super) fn memory(&self) -> Result<chatbot_session::Store, StageError> {
        let config = self.config();
        let options = MemoryOptions {
            generator: Some(Arc::clone(&self.clients.generator)),
            patch_model: config.ai.chat_model.clone(),
            default_model: config.ai.chat_model.clone(),
            patch_timeout: config.ai.timeout,
            guard: self.clients.guard.clone(),
            context_windows: chatbot_provider::ai::ContextWindowResolver::new(
                &config.ai.context_windows,
                config.ai.context_window_fallback,
            ),
            compaction: CompactionSettings::from(&config.workers.compaction),
        };
        chatbot_session::Store::start(self.db(), config.session.ttl, options).map_err(|error| {
            StageError::wrap(
                "build bot core",
                StageError::wrap("configure session compaction worker", error),
            )
        })
    }

    pub(super) fn service(
        &self,
        mut loaded: Loaded,
        memory: &chatbot_session::Store,
    ) -> Result<Service<Bot>, StageError> {
        let config = self.config();
        let options = self.options(std::mem::take(&mut loaded.schema));
        let quota = config.workers.draw.enabled.then(|| {
            let limit = i64::try_from(config.image.quota.daily).unwrap_or(i64::MAX);
            Arc::new(Enforcer::new(self.db(), limit))
        });
        let wiring = self.wiring(self.stores(memory, quota.clone()))?;
        let access = &config.access;
        let admin = &config.admin;
        let inbox = &config.mention_inbox;
        let parts = Parts {
            answer: answer::Parts {
                generator: Arc::clone(&self.clients.generator),
                composer: loaded.composer,
                guard: self.guard.clone(),
                memory: memory.clone(),
                renderer: loaded.renderer,
                messages: Arc::clone(&self.assets().messages),
                metrics: Arc::clone(&self.foundation.metrics),
                grounder: match &self.clients.web_search {
                    WebSearch::Grounded(client) => Some(Arc::clone(client) as Arc<dyn Grounder>),
                    WebSearch::Disabled | WebSearch::Native => None,
                },
            },
            draw: loaded
                .creator
                .zip(quota)
                .map(|(creator, quota)| chatbot_draw::Parts {
                    creator,
                    states: chatbot_draw::StateStore::new(self.db()),
                    quota,
                    prompts: Arc::clone(&self.assets().prompts),
                    guard: self.guard.clone(),
                    messages: Arc::clone(&self.assets().messages),
                    metrics: Arc::clone(&self.foundation.metrics),
                }),
            observed: Arc::new(observed::StateStore::new(self.db(), observed::TTL)),
            summarizer: self.summarizer()?,
            roster: Arc::new(Roster::from_room_scoped(
                &access.designated_user_names,
                &access.nickname_history_display_limits,
            )),
            admin_chat: adminchat::Chat::new(
                &admin.room_ids,
                admin
                    .enabled
                    .then(|| Arc::clone(&self.foundation.authorizer)),
                super::super::admin::summary(config),
            ),
            mentions: inbox.enabled.then(|| MentionInbox {
                store: (*self.foundation.mentions).clone(),
                access: AccessPolicy::new(&inbox.disabled_room_ids, &inbox.disabled_user_ids),
            }),
            retention: self.retention()?,
            extras: self.extras(&loaded.help),
        };
        Service::start(wiring, parts, options).map_err(created)
    }

    fn options(&self, schema: Map<String, Value>) -> Options {
        let config = self.config();
        let workers = &config.workers;
        let session = &config.session;
        let size = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        Options {
            command: workers.command,
            summary: workers.summary,
            draw: workers.draw,
            answer: self.answer_settings(schema),
            sessions: Limits {
                max_count: size(session.max_count),
                max_list: size(session.max_list_size),
                max_pinned: size(session.max_pinned),
            },
            lookup_timeout: config.ai_usage.question_status_lookup_timeout,
        }
    }

    fn answer_settings(&self, schema: Map<String, Value>) -> answer::Settings {
        let config = self.config();
        answer::Settings {
            generation_timeout: config.ai.stream_timeout,
            vision_timeout: config.image.vision_timeout,
            grounding_timeout: config.web_search.grounding_budget(),
            first_notice_delay: config.stream.first_delay,
            second_notice_delay: config.stream.second_delay,
            append_timeout: config.session.append_timeout,
            image_vision_min_budget: config.image.vision_min_budget,
            chat_model: config.ai.chat_model.clone(),
            image_model: config
                .image
                .vision_model
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            native_web_search: matches!(self.clients.web_search, WebSearch::Native),
            response_schema: schema,
        }
    }

    fn stores(&self, memory: &chatbot_session::Store, quota: Option<Arc<Enforcer>>) -> Stores {
        let config = self.config();
        let usage = usage::Repository::new(self.db());
        Stores {
            sessions: sessioncmd::Stores {
                db: self.db(),
                catalog: Arc::new(SessionCatalog::new(self.db(), config.session.ttl)),
                metadata: Arc::new(MetadataRepo::new(self.db())),
                replies: usage.clone(),
            },
            memory: memory.clone(),
            questions: question::Replies::new(usage, config.ai_usage.write_timeout),
            preferences: userprefs::Store::new(self.db()),
            escalation: config
                .guard
                .escalation
                .map(|policy| StateTracker::new(self.db(), policy)),
            quota,
            audit: self.foundation.audit.clone(),
            status: Arc::new(Probes::new(
                Dependencies {
                    valkey: Arc::new(self.foundation.valkey.clone()),
                    iris: self.clients.iris.clone(),
                    state: Arc::new(Origin(self.db())),
                },
                config.ready.timeout,
                config.ready.cache_ttl,
            )),
        }
    }

    fn windows(&self) -> ValkeyStore {
        ValkeyStore::new(self.foundation.valkey.connection())
    }

    fn wiring(&self, stores: Stores) -> Result<Wiring<Bot>, StageError> {
        let config = self.config();
        let (access, quota) = (&config.access, &config.image.quota);
        let media = ImageDownloader::new().map_err(|error| {
            StageError::wrap(
                "build bot core",
                StageError::wrap("create image downloader", error),
            )
        })?;
        Ok(Wiring {
            iris: (*self.clients.iris).clone(),
            stores,
            access: AccessLists::new(
                &access.banned_user_ids,
                &access.banned_room_ids,
                &quota.exempt_room_ids,
                &quota.exempt_user_ids,
            ),
            windows: self.windows(),
            messages: Arc::clone(&self.assets().messages),
            metrics: Arc::clone(&self.foundation.metrics),
            guard: self.guard.clone(),
            media,
            projection: NicknameProjection::new(self.db()),
        })
    }

    fn summarizer(&self) -> Result<Summarizer, StageError> {
        let config = self.config();
        let pool = &config.workers.summary;
        let limits = JobLimits::new(pool.attempt_timeout, pool.max_queue_age).ok_or_else(|| {
            created(StageError::leaf(
                "validate service options: validate worker options: summary job timeout and max queue age must be positive and bounded",
            ))
        })?;
        Ok(Summarizer {
            generator: Arc::clone(&self.clients.generator),
            guard: self.guard.clone(),
            prompts: Arc::clone(&self.assets().prompts),
            metrics: Arc::clone(&self.foundation.metrics),
            cursors: SummaryCursors::new(self.db()),
            model: config.ai.chat_model.clone(),
            limits,
        })
    }

    fn retention(&self) -> Result<Arc<Retention>, StageError> {
        let usage = &self.config().ai_usage;
        let policy = Policy::new(usage.retention_days, usage.prune_timeout).map_err(|error| {
            created(StageError::wrap(
                "validate service options",
                StageError::wrap("validate worker options", error),
            ))
        })?;
        let observer: Arc<dyn SaturationObserver> = self.foundation.metrics.clone();
        Ok(Arc::new(Retention::new(
            self.foundation.usage_rotation(),
            policy,
            observer,
        )))
    }

    fn extras(&self, help: &Help) -> Extras<Bot> {
        let settings = chatbot_emoticon::Settings {
            stat_interval: chatbot_emoticon::DEFAULT_STAT_CHECK_INTERVAL,
            ..chatbot_emoticon::Settings::default()
        };
        let observer: Arc<dyn chatbot_emoticon::Observer> = self.foundation.metrics.clone();
        Extras {
            hangang: Some((*self.clients.hangang).clone()),
            emoticons: Arc::new(Emoticons::open(self.db(), settings, Some(observer))),
            stock: self.clients.stock.clone(),
            help: Some(service::Help {
                cards: help.cards().to_vec(),
                gate: Limiter::new(self.windows(), DEFAULT_WINDOW),
            }),
            help_text: help.plaintext().to_owned(),
        }
    }
}
