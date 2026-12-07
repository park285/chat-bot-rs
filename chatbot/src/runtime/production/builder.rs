use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

use super::Bot;
use super::loaded::Loaded;
use crate::admin::{Probes, RuntimeSummary};
use crate::app::{Dependency, Origin};
use crate::bot::abuse::StateTracker;
use crate::bot::adminchat;
use crate::bot::answer::{self, SessionMemory};
use crate::bot::chatstats::{JobLimits, Summarizer, SummaryCursors};
use crate::bot::draw::{self, Creator};
use crate::bot::emoticon::{self, Emoticons};
use crate::bot::image::observed;
use crate::bot::media::ImageDownloader;
use crate::bot::mentioninbox::AccessPolicy;
use crate::bot::profile::{NicknameProjection, Roster};
use crate::bot::question::{self, Policy, Retention, SaturationObserver, Timeouts};
use crate::bot::questionhelp::{DEFAULT_WINDOW, Help, Limiter};
use crate::bot::quota::Enforcer;
use crate::bot::service::access::AccessLists;
use crate::bot::service::assembly::{
    self as service, Banned, Drawing, Extras, MentionInbox, Parts, Service,
};
use crate::bot::service::core::{StartError, Stores, Wiring};
use crate::bot::service::options::{Attached, Exempt, Options};
use crate::bot::sessioncmd::{self, Limits};
use crate::bot::types::normalize_string_set;
use crate::bot::usage;
use crate::config::{self, Config, WebSearch as SearchMode};
use crate::platform::promptguard::BlockingGuard;
use crate::platform::ttlwindow::ValkeyStore;
use crate::runtime::error::StageError;
use crate::runtime::{Assets, Clients, WebSearch};
use crate::session::{
    self, Catalog as SessionCatalog, CompactionSettings, MemoryOptions, MetadataRepo,
};
use crate::storage::statedb::StateDb;
use crate::storage::userprefs;
use crate::websearch::Grounder;

const GUARD_PERMIT_WAIT: Duration = Duration::from_secs(10);

pub(super) struct Builder<'a> {
    foundation: &'a super::Foundation,
    clients: Clients,
    guard: BlockingGuard,
}

fn created<E: std::error::Error + Send + Sync + 'static>(error: E) -> StageError {
    StageError::wrap(
        "build bot core",
        StageError::wrap("create bot service", error),
    )
}

impl<'a> Builder<'a> {
    pub(super) fn new(foundation: &'a super::Foundation, clients: Clients) -> Self {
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
        &self.clients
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

    pub(super) fn memory(&self) -> Result<session::Store, StageError> {
        let config = self.config();
        let options = MemoryOptions {
            generator: Some(Arc::clone(&self.clients.generator)),
            patch_model: config.ai.chat_model.clone(),
            default_model: config.ai.chat_model.clone(),
            patch_timeout: config.ai.timeout,
            guard: self.clients.guard.clone(),
            context_windows: crate::ai::ContextWindowResolver::new(
                &config.ai.context_windows,
                config.ai.context_window_fallback,
            ),
            compaction: CompactionSettings::from(&config.workers.compaction),
        };
        session::Store::start(self.db(), config.session.ttl, options).map_err(|error| {
            StageError::wrap(
                "build bot core",
                StageError::wrap("configure session compaction worker", error),
            )
        })
    }

    pub(super) fn service(
        &self,
        mut loaded: Loaded,
        memory: &session::Store,
    ) -> Result<Service<Bot>, StageError> {
        let options = self.options(std::mem::take(&mut loaded.schema));
        let attached = Attached {
            mention_repository: options.mention_inbox,
            grounder: self.grounder().is_some(),
            draw: loaded.creator.is_some(),
        };
        options
            .validate(attached)
            .map_err(|error| created(StartError::Options(error)))?;
        let metadata = Arc::new(MetadataRepo::new(self.db()));
        let quota = self.quota();
        let wiring = self.wiring(self.stores(memory, &metadata, quota.clone()))?;
        let memory = SessionMemory {
            store: memory.clone(),
            metadata,
        };
        let parts = self.parts(loaded, memory, quota.as_ref())?;
        Service::start(wiring, parts, options).map_err(created)
    }

    fn options(&self, schema: Map<String, Value>) -> Options {
        let config = self.config();
        let workers = &config.workers;
        Options {
            command: workers.command,
            summary: workers.summary,
            draw: workers.draw,
            answer: self.answer_settings(schema),
            image_vision_timeout: config.image.vision_timeout,
            sessions: session_limits(&config.session),
            lookup_timeout: config.ai_usage.question_status_lookup_timeout,
            mention_inbox: config.mention_inbox.enabled,
        }
    }

    fn answer_settings(&self, schema: Map<String, Value>) -> answer::Settings {
        let config = self.config();
        let grounding_timeout = match &config.web_search {
            SearchMode::AnthropicMessages(search) => search.grounding_timeout,
            SearchMode::Disabled | SearchMode::Native => Duration::ZERO,
        };
        answer::Settings {
            generation_timeout: config.ai.stream_timeout,
            vision_timeout: config.image.vision_timeout,
            grounding_timeout,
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

    fn grounder(&self) -> Option<Arc<dyn Grounder>> {
        match &self.clients.web_search {
            WebSearch::Grounded(client) => Some(Arc::clone(client) as Arc<dyn Grounder>),
            WebSearch::Disabled | WebSearch::Native => None,
        }
    }

    fn quota(&self) -> Option<Arc<Enforcer>> {
        let config = self.config();
        let limit = i64::try_from(config.image.quota.daily).unwrap_or(i64::MAX);
        config
            .workers
            .draw
            .enabled
            .then(|| Arc::new(Enforcer::new(self.db(), limit)))
    }

    fn stores(
        &self,
        memory: &session::Store,
        metadata: &Arc<MetadataRepo>,
        quota: Option<Arc<Enforcer>>,
    ) -> Stores {
        let config = self.config();
        let usage = usage::Repository::new(self.db());
        let timeouts = Timeouts {
            lookup: config.ai_usage.question_status_lookup_timeout,
            write: config.ai_usage.write_timeout,
        };
        Stores {
            sessions: sessioncmd::Stores {
                db: self.db(),
                catalog: Arc::new(SessionCatalog::new(self.db(), config.session.ttl)),
                metadata: Arc::clone(metadata),
                replies: usage.clone(),
            },
            memory: memory.clone(),
            questions: question::Replies::new(usage, timeouts),
            preferences: userprefs::Store::new(self.db()),
            escalation: config
                .guard
                .escalation
                .map(|policy| StateTracker::new(self.db(), policy)),
            quota,
            audit: self.foundation.audit.clone(),
            status: Arc::new(self.probes()),
        }
    }

    fn probes(&self) -> Probes {
        let ready = &self.config().ready;
        let valkey: Arc<dyn Dependency> = Arc::new(self.foundation.valkey.clone());
        let iris: Arc<dyn Dependency> = self.clients.iris.clone();
        Probes::new(Arc::new(Origin(self.db())), ready.timeout, ready.cache_ttl)
            .with_valkey(valkey)
            .with_iris(iris)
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

    fn parts(
        &self,
        loaded: Loaded,
        memory: SessionMemory,
        quota: Option<&Arc<Enforcer>>,
    ) -> Result<Parts<Bot>, StageError> {
        Ok(Parts {
            answer: self.answer(loaded.composer, loaded.renderer, memory),
            draw: self.drawing(loaded.creator, quota),
            observed: Arc::new(observed::StateStore::new(self.db(), observed::TTL)),
            summarizer: self.summarizer()?,
            roster: self.roster(),
            admin_chat: self.admin_chat(),
            banned: self.banned(),
            mentions: self.mentions(),
            retention: self.retention()?,
            extras: self.extras(&loaded.help),
        })
    }

    fn answer(
        &self,
        composer: Arc<crate::bot::promptcomposer::Composer>,
        renderer: Arc<crate::bot::response::Renderer>,
        memory: SessionMemory,
    ) -> answer::Parts<SessionMemory> {
        answer::Parts {
            generator: Arc::clone(&self.clients.generator),
            composer,
            guard: self.guard.clone(),
            memory,
            renderer,
            messages: Arc::clone(&self.assets().messages),
            metrics: Arc::clone(&self.foundation.metrics),
            grounder: self.grounder(),
            clock: SystemTime::now,
        }
    }

    fn drawing(
        &self,
        creator: Option<Arc<Creator>>,
        quota: Option<&Arc<Enforcer>>,
    ) -> Option<Drawing> {
        let (creator, quota) = (creator?, quota?);
        let exempt = &self.config().image.quota;
        Some(Drawing {
            parts: draw::Parts {
                creator,
                states: draw::StateStore::new(self.db()),
                quota: Arc::clone(quota),
                prompts: Arc::clone(&self.assets().prompts),
                guard: self.guard.clone(),
                messages: Arc::clone(&self.assets().messages),
                metrics: Arc::clone(&self.foundation.metrics),
            },
            exempt: Exempt {
                rooms: normalize_string_set(&exempt.exempt_room_ids),
                users: normalize_string_set(&exempt.exempt_user_ids),
            },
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

    fn roster(&self) -> Arc<Roster> {
        let access = &self.config().access;
        Arc::new(Roster::from_room_scoped(
            &access.designated_user_names,
            &access.nickname_history_display_limits,
        ))
    }

    fn admin_chat(&self) -> Option<adminchat::Chat> {
        let config = self.config();
        let admin = &config.admin;
        adminchat::Chat::new(
            &admin.room_ids,
            admin
                .enabled
                .then(|| Arc::clone(&self.foundation.authorizer)),
            RuntimeSummary::from_config(config),
        )
    }

    fn banned(&self) -> Banned {
        let access = &self.config().access;
        Banned {
            users: normalize_string_set(&access.banned_user_ids),
            rooms: normalize_string_set(&access.banned_room_ids),
        }
    }

    fn mentions(&self) -> Option<MentionInbox> {
        let inbox = &self.config().mention_inbox;
        inbox.enabled.then(|| MentionInbox {
            store: (*self.foundation.mentions).clone(),
            access: AccessPolicy::new(true, &inbox.disabled_room_ids, &inbox.disabled_user_ids),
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

    fn emoticons(&self) -> Emoticons {
        let settings = emoticon::Settings {
            stat_interval: emoticon::DEFAULT_STAT_CHECK_INTERVAL,
            ..emoticon::Settings::default()
        };
        let observer: Arc<dyn emoticon::Observer> = self.foundation.metrics.clone();
        Emoticons::open(&self.config().assets.emoticon_dir, settings, Some(observer))
    }

    fn extras(&self, help: &Help) -> Extras<Bot> {
        Extras {
            hangang: Some((*self.clients.hangang).clone()),
            emoticons: Arc::new(self.emoticons()),
            stock: self.clients.stock.clone(),
            help: Some(service::Help {
                cards: help.cards().to_vec(),
                gate: Limiter::new(self.windows(), DEFAULT_WINDOW),
            }),
            help_text: help.plaintext().to_owned(),
        }
    }
}

fn session_limits(session: &config::Session) -> Limits {
    let size = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
    Limits {
        max_count: size(session.max_count),
        max_list: size(session.max_list_size),
        max_pinned: size(session.max_pinned),
    }
}
