use std::sync::Arc;
use std::time::SystemTime;

use chatbot_features::mentioninbox::{AdmissionMetrics, MAX_CLAIM_ITEMS, Policy, PruneSettings};
use chatbot_platform::observability::Metrics;
use chatbot_platform::valkey::{self, Retry, Target};
use chatbot_provider::config::Config;
use chatbot_state::storage::statedb::{self, StateDb};
use chatbot_state::storage::webhook_inbox::AdmissionRecorder;
use envutil::Env;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use workercontract::{ProfileFileChecker, Registration, RegistryBuilder};

use super::assembly::{Assembly, Base, Core, Foundation};
use super::assets::Assets;
use super::environment::Loaded;
use super::error::StageError;
use super::workers;
use crate::app::{App, Dependency, MentionPrune, Parts, RunError, Sampler, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Logging {
    Install,
    Inherit,
}

#[derive(Debug)]
pub(super) enum Failure {
    Build(StageError),
    Run(RunError),
}

pub(super) async fn run<A: Assembly>(
    loaded: Loaded,
    logging: Logging,
    shutdown: CancellationToken,
    assembly: A,
) -> Result<(), Failure> {
    let Loaded { config, env } = loaded;
    let _guard = match logging {
        Logging::Install => Some(logging::install(&config.log).map_err(|error| {
            Failure::Build(StageError::wrap(
                "build runtime bootstrap",
                StageError::wrap("create logger", error),
            ))
        })?),
        Logging::Inherit => None,
    };
    #[cfg(target_os = "linux")]
    let _probe = healthprobe::ContainerProbe::start(&env, &["https://127.0.0.1:31001/health"])
        .map_err(|error| Failure::Build(StageError::wrap("start container healthcheck", error)))?;
    let app = start(config, &env, &shutdown, assembly)
        .await
        .map_err(Failure::Build)?;
    app.run(shutdown.cancelled()).await.map_err(Failure::Run)
}

async fn start<A: Assembly>(
    config: Config,
    env: &Env,
    shutdown: &CancellationToken,
    assembly: A,
) -> Result<App, StageError> {
    let foundation = foundation(config, env, shutdown).await?;
    match assembly.assemble(&foundation).await {
        Ok(core) => launch(foundation, core).await,
        Err(error) => {
            release(&foundation).await;
            Err(StageError::wrap_boxed("build bot service", error))
        }
    }
}

async fn foundation(
    config: Config,
    env: &Env,
    shutdown: &CancellationToken,
) -> Result<Foundation, StageError> {
    let config = Arc::new(config);
    let valkey = bootstrap_valkey(&config, shutdown).await?;
    let assets = Assets::load(&config.assets)
        .map_err(|error| StageError::wrap("prepare bot init", error))?;
    let db = open_state(&config).await?;
    let base = Base {
        config,
        db,
        valkey,
        metrics: Arc::new(Metrics::default()),
    };
    match Foundation::build(base, assets, env).await {
        Ok(foundation) => Ok(foundation),
        Err((base, error)) => {
            let _ = base.db.close().await;
            Err(error)
        }
    }
}

async fn bootstrap_valkey(
    config: &Config,
    shutdown: &CancellationToken,
) -> Result<valkey::Valkey, StageError> {
    let target =
        Target::parse(&valkey::Settings::from(&config.valkey)).map_err(bootstrap_valkey_failed)?;
    valkey::connect(&target, Retry::default(), shutdown)
        .await
        .map_err(bootstrap_valkey_failed)
}

fn bootstrap_valkey_failed<E: std::error::Error + Send + Sync + 'static>(error: E) -> StageError {
    StageError::wrap(
        "build runtime bootstrap",
        StageError::wrap("bootstrap valkey", error),
    )
}

async fn open_state(config: &Config) -> Result<Arc<StateDb>, StageError> {
    let db = statedb::open(config.state_db_path.clone())
        .await
        .map_err(|error| {
            StageError::wrap(
                "prepare bot init",
                StageError::wrap("open state database", error),
            )
        })?;
    if let Err(error) = statedb::read_origin(&db).await {
        return Err(match db.close().await {
            Ok(()) => StageError::wrap(
                "prepare bot init",
                StageError::wrap("require state origin", error),
            ),
            Err(close) => StageError::wrap(
                "prepare bot init",
                StageError::with_note("require state origin", error, close),
            ),
        });
    }
    Ok(Arc::new(db))
}

async fn release(foundation: &Foundation) {
    let deadline = Instant::now() + foundation.config.workers.shutdown_timeout;
    let _ = foundation.writer.close(deadline).await;
    foundation.clients.iris.close().await;
    let _ = foundation.db.close().await;
}

async fn launch<D: chatbot_state::inbox::Dispatcher + 'static>(
    foundation: Foundation,
    core: Core<D>,
) -> Result<App, StageError> {
    let Core {
        dispatcher,
        reconciler,
        workers,
        admin,
        session_locker,
        drains,
    } = core;
    let prepared = match Prepared::build(&foundation, workers) {
        Ok(prepared) => prepared,
        Err(error) => {
            close_drains(&foundation, &drains).await;
            release(&foundation).await;
            return Err(error);
        }
    };
    let parts = Parts {
        db: Arc::clone(&foundation.db),
        dispatcher,
        reconciler,
        analytics: Arc::clone(&foundation.analytics),
        writer: Arc::clone(&foundation.writer),
        registry: prepared.registry,
        checker: prepared.checker,
        audit: foundation.audit.clone(),
        iris: Some(foundation.clients.iris.clone() as Arc<dyn Dependency>),
        valkey: Some(Arc::new(foundation.valkey.clone()) as Arc<dyn Dependency>),
        metrics: Arc::clone(&foundation.metrics),
        admin,
        sampler: Some(Sampler::new(Arc::new(foundation.valkey.clone()))),
        mention_prune: Some(prepared.mention_prune),
        admission: prepared.admission,
        session_locker,
        drains,
    };
    match App::start(parts, Settings::from(&*foundation.config)).await {
        Ok(app) => Ok(app),
        Err(error) => {
            release(&foundation).await;
            Err(StageError::transparent(error))
        }
    }
}

struct Prepared {
    admission: Option<Recorder>,
    registry: RegistryBuilder,
    checker: Arc<ProfileFileChecker>,
    mention_prune: MentionPrune,
}

impl Prepared {
    fn build(foundation: &Foundation, workers: Vec<Registration>) -> Result<Self, StageError> {
        let admission = admission(foundation)?;
        let profile = foundation.config.workers.profile.clone();
        let checker = Arc::new(ProfileFileChecker::new(&profile, SystemTime::now()));
        let mut registry = RegistryBuilder::new(profile.clone(), Arc::clone(&checker));
        workers::register(&mut registry, &profile, workers)
            .map_err(|error| StageError::wrap("build stack worker registry", error))?;
        Ok(Self {
            admission,
            registry,
            checker,
            mention_prune: mention_prune(foundation)?,
        })
    }
}

type Recorder = Arc<dyn AdmissionRecorder>;

fn admission(foundation: &Foundation) -> Result<Option<Recorder>, StageError> {
    let config = &foundation.config;
    let inbox = &config.mention_inbox;
    if !inbox.enabled {
        return Ok(None);
    }
    let policy = Policy {
        enabled: true,
        disabled_room_ids: inbox.disabled_room_ids.clone(),
        disabled_user_ids: inbox.disabled_user_ids.clone(),
        banned_user_ids: config.access.banned_user_ids.clone(),
        banned_room_ids: config.access.banned_room_ids.clone(),
        recent_window: inbox.recent_window,
        retention: inbox.retention,
        claim_limit: MAX_CLAIM_ITEMS,
    };
    let metrics: Arc<dyn AdmissionMetrics> = foundation.metrics.clone();
    let recorder = foundation
        .mentions
        .admission_recorder(&policy, metrics)
        .map_err(|error| {
            StageError::wrap(
                "build durable webhook inbox",
                StageError::wrap("create mention inbox admission recorder", error),
            )
        })?;
    Ok(Some(Arc::new(recorder)))
}

async fn close_drains(foundation: &Foundation, drains: &[crate::app::Drain]) {
    let deadline = Instant::now() + foundation.config.workers.shutdown_timeout;
    for drain in drains {
        if let Err(error) = drain.close(deadline).await {
            tracing::warn!(
                error = &*error as &(dyn std::error::Error + 'static),
                "app_close_step_failed"
            );
        }
    }
}

fn mention_prune(foundation: &Foundation) -> Result<MentionPrune, StageError> {
    let settings = &foundation.config.mention_inbox;
    let prune = PruneSettings::new(
        settings.retention,
        settings.prune_interval,
        usize::try_from(settings.prune_batch_size).unwrap_or(usize::MAX),
    )
    .map_err(|error| {
        StageError::wrap(
            "build mention inbox prune loop",
            StageError::wrap("create mention inbox prune loop", error),
        )
    })?;
    Ok(MentionPrune {
        repository: Arc::clone(&foundation.mentions),
        settings: prune,
    })
}
