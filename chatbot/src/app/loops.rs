use std::sync::Arc;
use std::time::Duration;

use chatbot_admin::audit::AuditLog;
use chatbot_commands::image::observed;
use chatbot_commands::sessioncmd;
use chatbot_features::mentioninbox::{PruneSettings, StateRepository};
use chatbot_features::userlock::InMemoryLocker;
use chatbot_features::{abuse, draw};
use chatbot_provider::config;
use chatbot_service::userlock::owner_has_active_lock;
use chatbot_state::session::{self, memoryv2};
use chatbot_state::storage::statedb::{StateDb, Tx};
use chatbot_state::storage::webhook_inbox::prune_nonce;
use sqlitedb::{WriteError, WriteOptions};
use thiserror::Error;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;

pub(super) const EXPIRY_INTERVAL: Duration = Duration::from_mins(1);
const EXPIRY_BATCH: usize = 512;
const SESSION_PRUNE: sessioncmd::PruneLimits = sessioncmd::PruneLimits {
    total: EXPIRY_BATCH,
    per_write: std::num::NonZeroUsize::new(16).expect("positive session write batch"),
};
const EXPIRY_DOMAIN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Error)]
#[error(transparent)]
pub(super) struct PruneError(pub Box<dyn std::error::Error + Send + Sync>);

pub(super) type Prune = Arc<dyn Fn(&Tx<'_>, usize) -> Result<usize, PruneError> + Send + Sync>;

pub(super) enum Domain {
    Write {
        name: &'static str,
        prune: Prune,
    },
    Sessions {
        policy: sessioncmd::PrunePolicy,
        locker: Option<InMemoryLocker>,
    },
}

impl Domain {
    pub(super) const fn name(&self) -> &'static str {
        match self {
            Self::Write { name, .. } => name,
            Self::Sessions { .. } => "session",
        }
    }
}

fn domain<E: std::error::Error + Send + Sync + 'static>(
    name: &'static str,
    prune: impl Fn(&Tx<'_>, usize) -> Result<usize, E> + Send + Sync + 'static,
) -> Domain {
    Domain::Write {
        name,
        prune: Arc::new(move |tx: &Tx<'_>, limit: usize| {
            prune(tx, limit).map_err(|error| PruneError(Box::new(error)))
        }),
    }
}

pub(super) fn expiry_domains(
    audit: AuditLog,
    session: config::Session,
    session_locker: Option<InMemoryLocker>,
) -> Vec<Domain> {
    let policy = sessioncmd::PrunePolicy {
        max_count: usize::try_from(session.max_count).unwrap_or(usize::MAX),
        stale_ttl: session.ttl,
    };
    vec![
        domain("nonce", prune_nonce),
        domain("catalog", session::prune_expired),
        domain("context", memoryv2::prune_expired),
        Domain::Sessions {
            policy,
            locker: session_locker,
        },
        domain("draw", draw::prune_expired),
        domain("observed", observed::prune_expired),
        domain("abuse", abuse::prune_expired),
        domain("audit", move |tx: &Tx<'_>, limit: usize| {
            audit.prune_expired(tx, limit)
        }),
    ]
}

pub(super) fn ticker(period: Duration) -> Interval {
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticks
}

async fn tick(ticks: &mut Interval, cancel: &CancellationToken) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => false,
        _ = ticks.tick() => true,
    }
}

pub(super) async fn run_expiry(
    db: Arc<StateDb>,
    domains: Vec<Domain>,
    interval: Duration,
    cancel: CancellationToken,
) {
    prune_domains(&db, &domains, &cancel).await;
    let mut ticks = ticker(interval);
    while tick(&mut ticks, &cancel).await {
        prune_domains(&db, &domains, &cancel).await;
    }
}

async fn prune_domains(db: &StateDb, domains: &[Domain], cancel: &CancellationToken) {
    for domain in domains {
        if cancel.is_cancelled() {
            return;
        }
        let pruned = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            pruned = prune_domain(db, domain) => pruned,
        };
        if let Err(error) = pruned {
            tracing::warn!(
                domain = domain.name(),
                error = &error as &(dyn std::error::Error + 'static),
                "state_expiry_failed"
            );
        }
    }
}

pub(super) async fn prune_domain(
    db: &StateDb,
    domain: &Domain,
) -> Result<usize, WriteError<PruneError>> {
    let deadline = Instant::now() + EXPIRY_DOMAIN_TIMEOUT;
    let options = WriteOptions {
        deadline: Some(deadline),
        ..WriteOptions::default()
    };
    match domain {
        Domain::Write { prune, .. } => {
            let prune = Arc::clone(prune);
            db.write(options, move |tx| prune(tx, EXPIRY_BATCH)).await
        }
        Domain::Sessions { policy, locker } => {
            prune_session_batches(db, *policy, locker.clone(), deadline).await
        }
    }
}

async fn prune_session_batches(
    db: &StateDb,
    policy: sessioncmd::PrunePolicy,
    locker: Option<InMemoryLocker>,
    deadline: Instant,
) -> Result<usize, WriteError<PruneError>> {
    let skip = move |room: &str, user: &str| {
        locker
            .as_ref()
            .is_some_and(|value| owner_has_active_lock(value, room, user))
    };
    let screen = skip.clone();
    let read = db.read(move |conn| policy.plan(conn, SESSION_PRUNE, screen));
    let batches = tokio::time::timeout_at(deadline, read)
        .await
        .map_err(|_| WriteError::Expired)?
        .map_err(|error| WriteError::Aborted(PruneError(Box::new(error))))?;
    let mut pruned = 0;
    for plan in batches {
        let skip = skip.clone();
        let options = WriteOptions {
            deadline: Some(deadline),
            ..WriteOptions::default()
        };
        pruned += db
            .write(options, move |tx| {
                sessioncmd::prune_sessions(tx, plan, SESSION_PRUNE.per_write.get(), skip)
                    .map_err(|error| PruneError(Box::new(error)))
            })
            .await?;
    }
    Ok(pruned)
}

pub(super) struct Pruning {
    pub interval: Duration,
    pub failed: &'static str,
}

pub(super) async fn run_prune<F, R, T, E>(pruning: Pruning, prune: F, cancel: CancellationToken)
where
    F: Fn() -> R + Send,
    R: Future<Output = Result<T, E>> + Send,
    E: std::error::Error + 'static,
{
    let mut ticks = ticker(pruning.interval);
    loop {
        let pruned = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            pruned = prune() => pruned,
        };
        if let Err(error) = pruned {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "{}",
                pruning.failed
            );
        }
        if !tick(&mut ticks, &cancel).await {
            return;
        }
    }
}

pub(super) async fn run_mention_prune(
    repository: &StateRepository,
    settings: PruneSettings,
    cancel: CancellationToken,
) {
    tracing::info!(
        interval = ?settings.interval(),
        "mention_inbox_prune_started"
    );
    let pruning = Pruning {
        interval: settings.interval(),
        failed: "mention_inbox_prune_failed",
    };
    run_prune(pruning, || repository.prune_once(&settings), cancel).await;
}

pub(super) async fn run_warmer<F, R>(interval: Duration, warm: F, cancel: CancellationToken)
where
    F: Fn() -> R + Send + Sync,
    R: Future<Output = ()> + Send,
{
    if !warm_or_cancel(&warm, &cancel).await {
        return;
    }
    let mut ticks = ticker(interval);
    while tick(&mut ticks, &cancel).await && warm_or_cancel(&warm, &cancel).await {}
}

async fn warm_or_cancel<F, R>(warm: &F, cancel: &CancellationToken) -> bool
where
    F: Fn() -> R + Send + Sync,
    R: Future<Output = ()> + Send,
{
    tokio::select! {
        biased;
        () = warm() => true,
        () = cancel.cancelled() => false,
    }
}
