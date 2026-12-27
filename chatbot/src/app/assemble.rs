use std::sync::Arc;

use std::time::Duration;

use chatbot_admin::audit::AuditLog;
use chatbot_emoticon::parse::ordering_partition_key;
use chatbot_features::userlock::InMemoryLocker;
use chatbot_inbox::{Dispatcher, Inbox};
use chatbot_observability::Metrics;
use chatbot_observability::analytics::{self, PRUNE_INTERVAL, Recorder};
use chatbot_observability::health::{Dependencies, Dependency};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::webhook_inbox::{InboxPolicy, Repository};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use workercontract::{
    ProfileFileChecker, QueueScope, QueueTarget, Registration, Registry, RegistryBuilder, Totals,
};

use super::auth::BearerToken;
use super::background::BackgroundLoop;
use super::close::{Budgets, Plan, Step, StepError, StepFuture};
use super::console::{Mounted, Shared};
use super::ingress::{self, Ingress, WebhookHandler};
use super::inputs::{Drain, MentionPrune, Quiesce, Sampler};
use super::listener::Diagnostics;
use super::loops::{self, EXPIRY_INTERVAL, Pruning};
use super::metrics::Exposition;
use super::readiness::{self, Checks, Readiness, ReadyCache};
use super::routes::Table;
use super::serve::Servers;
use super::{App, CleanupFailure, Parts, Settings, StartError, StartFailure};

struct Core {
    db: Arc<StateDb>,
    metrics: Arc<Metrics>,
    inbox: Inbox,
    handler: Arc<WebhookHandler>,
    readiness: Arc<Readiness>,
    exposition: Arc<Exposition>,
    writer: Arc<analytics::Writer>,
    clients: Clients,
    budgets: Budgets,
    warmer_failed: CancellationToken,
    runtime: CancellationToken,
}

struct Clients {
    iris: Arc<dyn Dependency>,
    valkey: Arc<dyn Dependency>,
}

struct Maintenance {
    checker: Arc<ProfileFileChecker>,
    analytics: Arc<analytics::Repository>,
    audit: AuditLog,
    sampler: Option<Sampler>,
    mention_prune: Option<MentionPrune>,
    session_locker: Option<InMemoryLocker>,
}

impl Maintenance {
    fn from_parts<D>(parts: &Parts<D>) -> Self {
        Self {
            checker: Arc::clone(&parts.checker),
            analytics: Arc::clone(&parts.analytics),
            audit: parts.audit.clone(),
            sampler: None,
            mention_prune: None,
            session_locker: parts.session_locker.clone(),
        }
    }

    fn shared(&self, core: &Core) -> Shared {
        Shared {
            readiness: Arc::clone(&core.readiness),
            audit: self.audit.clone(),
            analytics: Arc::clone(&self.analytics),
            metrics: Arc::clone(&core.metrics),
        }
    }
}

struct Extensions {
    admin: Option<Mounted>,
    drains: Vec<Drain>,
}

struct Loops {
    profile: Arc<BackgroundLoop>,
    maintenance: Vec<Arc<BackgroundLoop>>,
}

pub(super) async fn start<D: Dispatcher>(
    parts: Parts<D>,
    settings: Settings,
) -> Result<App, StartError> {
    let runtime = CancellationToken::new();
    let budget = settings.worker_shutdown;
    let cache = Arc::new(ReadyCache::new(settings.ready.cache_ttl));
    let inbox = match start_inbox(&parts, &settings, &runtime, &cache) {
        Ok(inbox) => inbox,
        Err(failure) => {
            let mut error = StartError::new(failure);
            abandon(parts.drains, &mut error, budget).await;
            return Err(error);
        }
    };
    match assemble(parts, settings, inbox.clone(), runtime, cache) {
        Ok(app) => Ok(app),
        Err(abandoned) => Err(unwind(&inbox, abandoned, budget).await),
    }
}

async fn unwind(inbox: &Inbox, abandoned: Abandoned, budget: Duration) -> StartError {
    let Abandoned { mut error, drains } = abandoned;
    for drain in &drains {
        if let Err(failure) = drain.quiesce() {
            error.cleanup(CleanupFailure::Drain {
                name: drain.name(),
                error: failure,
            });
        }
    }
    if let Err(closed) = inbox.close(Instant::now() + budget).await {
        error.cleanup(CleanupFailure::Inbox(closed));
    }
    abandon(drains, &mut error, budget).await;
    if let Err(settled) = inbox.settled(Instant::now() + budget).await {
        error.cleanup(CleanupFailure::Inbox(settled));
    }
    error
}

struct Abandoned {
    error: StartError,
    drains: Vec<Drain>,
}

impl Abandoned {
    fn new(failure: StartFailure, drains: Vec<Drain>) -> Self {
        Self {
            error: StartError::new(failure),
            drains,
        }
    }
}

async fn abandon(drains: Vec<Drain>, error: &mut StartError, budget: Duration) {
    let deadline = Instant::now() + budget;
    for drain in drains {
        let name = drain.name();
        if let Err(closed) = drain.close_after_start_failure(deadline).await {
            error.cleanup(CleanupFailure::Drain {
                name,
                error: closed,
            });
        }
    }
}

fn start_inbox<D: Dispatcher>(
    parts: &Parts<D>,
    settings: &Settings,
    runtime: &CancellationToken,
    cache: &ReadyCache,
) -> Result<Inbox, StartFailure> {
    let policy = InboxPolicy {
        lease: settings.inbox.processing_lease,
        terminal_retention: settings.inbox.terminal_retention,
    };
    let mut repo = Repository::new(
        Arc::clone(&parts.db),
        policy,
        Arc::clone(&parts.reconciler),
        ordering_partition_key,
    )
    .map_err(StartFailure::InboxRepository)?;
    if let Some(recorder) = &parts.admission {
        repo = repo.with_admission_recorder(Arc::clone(recorder));
    }
    let analytics: Arc<dyn Recorder> = parts.writer.clone();
    let inbox_parts = chatbot_inbox::Parts {
        repo: Arc::new(repo),
        dispatcher: Arc::clone(&parts.dispatcher),
        analytics,
        dispatch_ready: Arc::clone(&cache.dispatch),
    };
    Inbox::start(
        inbox_parts,
        super::settings::inbox_settings(&settings.inbox),
        runtime,
    )
    .map_err(StartFailure::InboxRuntime)
}

fn assemble<D>(
    parts: Parts<D>,
    settings: Settings,
    inbox: Inbox,
    runtime: CancellationToken,
    cache: Arc<ReadyCache>,
) -> Result<App, Abandoned> {
    let mut maintenance = Maintenance::from_parts(&parts);
    let Parts {
        db,
        writer,
        registry,
        iris,
        valkey,
        metrics,
        admin,
        sampler,
        mention_prune,
        drains,
        ..
    } = parts;
    maintenance.sampler = sampler;
    maintenance.mention_prune = mention_prune;
    let prepared = ingress::webhook_handler(inbox.clone(), Arc::clone(&db), &settings, &metrics)
        .map_err(StartFailure::WebhookHandler)
        .and_then(|handler| Ok((Arc::new(handler), Arc::new(seal(registry, &inbox)?))));
    let (handler, registry) = match prepared {
        Ok(prepared) => prepared,
        Err(failure) => return Err(Abandoned::new(failure, drains)),
    };
    let clients = Clients { iris, valkey };
    let core = Core {
        readiness: Arc::new(readiness(
            &db,
            &clients,
            &inbox,
            cache,
            settings.ready.timeout,
        )),
        exposition: Arc::new(exposition(Arc::clone(&metrics), &handler, &inbox, registry)),
        db,
        metrics,
        inbox,
        handler,
        writer,
        clients,
        budgets: budgets(&settings),
        warmer_failed: CancellationToken::new(),
        runtime,
    };
    let extensions = Extensions {
        admin: admin.map(|admin| admin.mount(maintenance.shared(&core))),
        drains,
    };
    let loops = start_loops(&core, &settings, maintenance);
    Ok(finish(&core, loops, settings, extensions))
}

const fn budgets(settings: &Settings) -> Budgets {
    Budgets {
        http: settings.http.shutdown,
        workers: settings.worker_shutdown,
    }
}

fn finish(core: &Core, loops: Loops, settings: Settings, extensions: Extensions) -> App {
    let Extensions { admin, drains } = extensions;
    let servers = Arc::new(Servers::default());
    let plan = plan(core, loops, &servers, drains);
    let ingress = Ingress {
        table: Table::ingress(&settings, admin.is_some()),
        handler: Arc::clone(&core.handler),
        readiness: Arc::clone(&core.readiness),
        exposition: Arc::clone(&core.exposition),
        token: BearerToken::new(settings.metrics.auth_token.expose()),
        admin,
    };
    let diagnostics = Diagnostics {
        table: Table::listener(),
        exposition: Arc::clone(&core.exposition),
        token: BearerToken::new(settings.metrics.auth_token.expose()),
    };
    App {
        settings,
        ingress: Arc::new(ingress),
        diagnostics: Arc::new(diagnostics),
        servers,
        inbox: core.inbox.clone(),
        plan,
        warmer_failed: core.warmer_failed.clone(),
        runtime: core.runtime.clone(),
    }
}

fn readiness(
    db: &Arc<StateDb>,
    clients: &Clients,
    inbox: &Inbox,
    cache: Arc<ReadyCache>,
    timeout: Duration,
) -> Readiness {
    let checks = Checks {
        dependencies: Dependencies {
            valkey: Arc::clone(&clients.valkey),
            iris: Arc::clone(&clients.iris),
            state: Checks::state(Arc::clone(db)),
        },
        runtime_failed: runtime_failure(inbox),
        wake_dispatch: {
            let inbox = inbox.clone();
            Box::new(move || inbox.wake_dispatch())
        },
    };
    Readiness::new(checks, cache, timeout)
}

fn runtime_failure(inbox: &Inbox) -> readiness::RuntimeFailure {
    let inbox = inbox.clone();
    Box::new(move || inbox.failure().is_some())
}

fn seal(mut registry: RegistryBuilder, inbox: &Inbox) -> Result<Registry, StartFailure> {
    let (executor, queue, totals) = (inbox.clone(), inbox.clone(), inbox.clone());
    registry
        .register(Registration {
            worker_id: chatbot_inbox::WORKER_KIND.to_owned(),
            queue_target: QueueTarget::Sqlite(QueueScope::Shared),
            per_job_deadline_validated: false,
            executor: Some(Box::new(move || Some(executor.executor_snapshot()))),
            queue: Some(Box::new(move || queue.queue_snapshot())),
            totals: Totals::Snapshot(Box::new(move || totals.totals())),
        })
        .map_err(StartFailure::RegisterWorker)?;
    registry.seal().map_err(StartFailure::SealRegistry)
}

fn exposition(
    metrics: Arc<Metrics>,
    handler: &Arc<WebhookHandler>,
    inbox: &Inbox,
    registry: Arc<Registry>,
) -> Exposition {
    let (handler, inbox) = (Arc::clone(handler), inbox.clone());
    Exposition {
        webhook: metrics,
        signatures: Box::new(move || handler.signature_version_diagnostics()),
        inbox: Some(Box::new(move || inbox.diagnostics())),
        registry: Some(registry),
    }
}

fn start_loops(core: &Core, settings: &Settings, maintenance: Maintenance) -> Loops {
    let Maintenance {
        checker,
        analytics,
        audit,
        sampler,
        mention_prune,
        session_locker,
    } = maintenance;
    let runtime = &core.runtime;
    let profile = BackgroundLoop::start(runtime, "worker_profile_checker", |cancel| async move {
        tokio::select! {
            () = cancel.cancelled() => {}
            () = checker.run() => {}
        }
    });
    let db = Arc::clone(&core.db);
    let domains = loops::expiry_domains(audit, settings.session, session_locker);
    let expiry = BackgroundLoop::start(runtime, "state_expiry", |cancel| {
        loops::run_expiry(db, domains, EXPIRY_INTERVAL, cancel)
    });
    let readiness = Arc::clone(&core.readiness);
    let interval = readiness::warm_interval(settings.ready.cache_ttl);
    let warmer = BackgroundLoop::start_observed(
        runtime,
        "ready_cache_warmer",
        Some(core.warmer_failed.clone()),
        |cancel| async move {
            loops::run_warmer(interval, || readiness.warm(), cancel).await;
        },
    );
    let mut maintenance = vec![Arc::new(expiry), Arc::new(warmer)];
    maintenance.extend(optional_loops(core, sampler, mention_prune));
    let analytics_pruning = Pruning {
        interval: PRUNE_INTERVAL,
        failed: "admin_analytics_prune_failed",
    };
    let prune = BackgroundLoop::start(runtime, "analytics_prune_loop", |cancel| async move {
        loops::run_prune(analytics_pruning, || analytics.prune(), cancel).await;
    });
    maintenance.push(Arc::new(prune));
    Loops {
        profile: Arc::new(profile),
        maintenance,
    }
}

fn optional_loops(
    core: &Core,
    sampler: Option<Sampler>,
    mention_prune: Option<MentionPrune>,
) -> Vec<Arc<BackgroundLoop>> {
    let runtime = &core.runtime;
    let metrics = Arc::clone(&core.metrics);
    let sampler = sampler.map(|sampler| {
        BackgroundLoop::start(runtime, "valkey_observation_sampler", |cancel| {
            sampler.run(metrics, cancel)
        })
    });
    let mention_prune = mention_prune.map(|prune| {
        BackgroundLoop::start(runtime, "mention_inbox_prune_loop", |cancel| {
            prune.run(cancel)
        })
    });
    sampler
        .into_iter()
        .chain(mention_prune)
        .map(Arc::new)
        .collect()
}

fn plan(core: &Core, loops: Loops, servers: &Arc<Servers>, drains: Vec<Drain>) -> Plan {
    let resources = resource_steps(core, servers);
    let (quiesce, workers) = worker_steps(core, drains);
    Plan {
        ingress: vec![Servers::h3_step(servers)],
        admission: vec![step(
            "webhook admission",
            &core.handler,
            |handler, deadline| async move {
                let grace = deadline.saturating_duration_since(Instant::now());
                if let Err(error) = handler.close_within(grace).await {
                    tracing::warn!(%error, "webhook_admission_grace_expired");
                    handler.close().await;
                }
                Ok(())
            },
        )],
        profile: vec![loops.profile],
        loops: loops.maintenance,
        quiesce,
        release_buffered: Some(step(
            "buffered webhook claims",
            &Arc::new(core.inbox.clone()),
            |inbox, deadline| async move {
                inbox
                    .release_buffered(deadline)
                    .await
                    .map_err(StepError::from)
            },
        )),
        workers,
        outputs: vec![
            step(
                "webhook inbox settlements",
                &Arc::new(core.inbox.clone()),
                |inbox, deadline| async move { inbox.settled(deadline).await.map_err(StepError::from) },
            ),
            step(
                "analytics writer",
                &core.writer,
                |writer, deadline| async move { writer.close(deadline).await.map_err(StepError::from) },
            ),
        ],
        resources,
        budgets: core.budgets,
        runtime: core.runtime.clone(),
    }
}

fn resource_steps(core: &Core, servers: &Arc<Servers>) -> Vec<Step> {
    vec![
        client_step("iris client", &core.clients.iris),
        step("state database", &core.db, |db, _| async move {
            db.close().await.map_err(StepError::from)
        }),
        Servers::listener_step(servers, core.budgets.http),
        client_step("valkey client", &core.clients.valkey),
    ]
}

fn client_step(name: &'static str, client: &Arc<dyn Dependency>) -> Step {
    step(name, client, |client, _| async move {
        client.close().await;
        Ok(())
    })
}

fn worker_steps(core: &Core, drains: Vec<Drain>) -> (Option<Step>, Vec<Step>) {
    let mut steps = Vec::with_capacity(drains.len() + 1);
    steps.push(step(
        "webhook inbox",
        &Arc::new(core.inbox.clone()),
        |inbox, deadline| async move { inbox.close(deadline).await.map_err(StepError::from) },
    ));
    let mut quiesces: Vec<Quiesce> = Vec::new();
    for drain in drains {
        quiesces.extend(drain.quiesce);
        steps.push(drain.step);
    }
    let quiesce = (!quiesces.is_empty()).then(|| {
        Step::new("quiesce child jobs", move |_| -> StepFuture {
            for quiesce in &quiesces {
                quiesce();
            }
            Box::pin(std::future::ready(Ok(())))
        })
    });
    (quiesce, steps)
}

fn step<T, F, R>(name: &'static str, target: &Arc<T>, close: F) -> Step
where
    T: ?Sized + Send + Sync + 'static,
    F: Fn(Arc<T>, Instant) -> R + Send + Sync + 'static,
    R: Future<Output = Result<(), StepError>> + Send + 'static,
{
    let target = Arc::clone(target);
    Step::new(name, move |deadline| {
        Box::pin(close(Arc::clone(&target), deadline))
    })
}
