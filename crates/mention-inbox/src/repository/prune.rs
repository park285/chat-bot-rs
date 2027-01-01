use std::time::{Duration, SystemTime};

use chatbot_platform::mention_digest::Resolution;
use chatbot_state::storage::statedb::{Tx, unix_ms};
use sqlitedb::rusqlite::params;

use super::super::error::{Error, Invalid};
use super::super::model::PruneResult;
use super::super::queries::{
    COUNT_PENDING, DELETE_DELIVERED_CLAIMS, DELETE_TERMINAL_ITEMS, EXPIRE_PENDING, EXPIRED_CLAIMS,
};
use super::{
    StateRepository,
    transition::{expire_claim, replay_cutoff_ms},
};
use crate::lock::ClaimLocks;

const BATCH_PAUSE: Duration = Duration::from_millis(50);
pub const MAX_BATCHES_PER_PASS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PruneSettings {
    retention: Duration,
    interval: Duration,
    batch_size: usize,
}

impl PruneSettings {
    pub const fn new(
        retention: Duration,
        interval: Duration,
        batch_size: usize,
    ) -> Result<Self, Error> {
        if retention.is_zero() {
            return Err(Error::Invalid(Invalid::ZeroRetention));
        }
        if interval.is_zero() {
            return Err(Error::Invalid(Invalid::ZeroInterval));
        }
        if batch_size == 0 {
            return Err(Error::Invalid(Invalid::ZeroBatchSize));
        }
        Ok(Self {
            retention,
            interval,
            batch_size,
        })
    }

    pub const fn interval(&self) -> Duration {
        self.interval
    }
}

#[derive(Clone, Copy)]
enum Sweep {
    ExpirePending,
    DeleteTerminalItems,
    DeleteFinishedClaims,
}

impl Sweep {
    const fn statement(self) -> (&'static str, &'static str) {
        match self {
            Self::ExpirePending => (EXPIRE_PENDING, "expire pending mention inbox items"),
            Self::DeleteTerminalItems => {
                (DELETE_TERMINAL_ITEMS, "delete terminal mention inbox items")
            }
            Self::DeleteFinishedClaims => (
                DELETE_DELIVERED_CLAIMS,
                "delete finished mention digest claims",
            ),
        }
    }
}

impl StateRepository {
    pub async fn prune_once(&self, settings: &PruneSettings) -> Result<PruneResult, Error> {
        let before = SystemTime::now()
            .checked_sub(settings.retention)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let result = self.prune(before, settings.batch_size).await?;
        if result.expired_pending + result.deleted_items + result.deleted_claims > 0 {
            tracing::info!(
                expired_pending = result.expired_pending,
                deleted_items = result.deleted_items,
                deleted_claims = result.deleted_claims,
                "mention_inbox_prune_finished"
            );
        }
        Ok(result)
    }

    pub async fn prune(&self, before: SystemTime, batch_size: usize) -> Result<PruneResult, Error> {
        if batch_size == 0 {
            return Err(Error::Invalid(Invalid::ZeroBatchSize));
        }
        self.expire_claims(batch_size.min(64)).await?;
        let before_ms = unix_ms(before);
        let mut result = PruneResult {
            expired_pending: self
                .drain(Sweep::ExpirePending, before_ms, batch_size)
                .await?,
            ..PruneResult::default()
        };
        if result.expired_pending > 0 {
            self.metrics
                .observe_mention_inbox_resolve(Resolution::Expired, result.expired_pending);
        }
        result.deleted_items = self
            .drain(Sweep::DeleteTerminalItems, before_ms, batch_size)
            .await?;
        result.deleted_claims = self
            .drain(Sweep::DeleteFinishedClaims, before_ms, batch_size)
            .await?;
        result.pending = self.count_pending().await?;
        self.metrics.set_mention_digest_pending(result.pending);
        Ok(result)
    }

    async fn expire_claims(&self, batch_size: usize) -> Result<(), Error> {
        let mut after = (i64::MIN, String::new());
        for batch in 0..MAX_BATCHES_PER_PASS {
            if batch > 0 {
                tokio::time::sleep(BATCH_PAUSE).await;
            }
            let locks = self.locks.clone();
            let (resolved, next) = self
                .write(move |tx| expire_batch(tx, &locks, &after, batch_size))
                .await?;
            if resolved > 0 {
                self.metrics
                    .observe_mention_inbox_resolve(Resolution::PermanentFailure, resolved);
            }
            let Some(next) = next else { break };
            after = next;
        }
        Ok(())
    }

    async fn drain(&self, sweep: Sweep, before_ms: i64, batch_size: usize) -> Result<usize, Error> {
        let mut total = 0;
        for batch in 0..MAX_BATCHES_PER_PASS {
            if batch > 0 {
                tokio::time::sleep(BATCH_PAUSE).await;
            }
            let affected = self.sweep_batch(sweep, before_ms, batch_size).await?;
            total += affected;
            if affected < batch_size {
                break;
            }
        }
        Ok(total)
    }

    async fn sweep_batch(
        &self,
        sweep: Sweep,
        before_ms: i64,
        batch_size: usize,
    ) -> Result<usize, Error> {
        let limit = i64::try_from(batch_size).unwrap_or(i64::MAX);
        self.write(move |tx| {
            let (statement, action) = sweep.statement();
            match sweep {
                Sweep::ExpirePending => {
                    tx.execute(statement, params![before_ms, limit, tx.now_ms()])
                }
                Sweep::DeleteTerminalItems | Sweep::DeleteFinishedClaims => {
                    tx.execute(statement, params![before_ms, limit])
                }
            }
            .map_err(Error::sql(action))
        })
        .await
    }

    pub async fn count_pending(&self) -> Result<usize, Error> {
        self.db
            .read(|connection| {
                connection
                    .query_row(COUNT_PENDING, [], |row| row.get::<_, i64>(0))
                    .map(|count| usize::try_from(count).unwrap_or_default())
                    .map_err(Error::sql("count pending mention inbox items"))
            })
            .await
    }
}

type ClaimPosition = (i64, String);
type ExpirationPage = (usize, Option<ClaimPosition>);

fn expire_batch(
    tx: &Tx<'_>,
    locks: &ClaimLocks,
    after: &ClaimPosition,
    batch_size: usize,
) -> Result<ExpirationPage, Error> {
    let cutoff = replay_cutoff_ms(tx.now());
    let limit = i64::try_from(batch_size).unwrap_or(i64::MAX);
    let action = "select expired mention digest claims";
    let rows = tx
        .prepare_cached(EXPIRED_CLAIMS)
        .map_err(Error::sql(action))?
        .query_map(params![cutoff, after.0, after.1, limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(Error::sql(action))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::sql(action))?;
    let mut resolved = 0;
    for (_, id) in &rows {
        resolved += expire_claim(tx, locks, id)?.unwrap_or_default();
    }
    let next = rows.last().filter(|_| rows.len() == batch_size).cloned();
    Ok((resolved, next))
}
