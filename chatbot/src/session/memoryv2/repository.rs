mod append;
mod catalog;
mod commit;
mod error;
mod load;
mod queries;

use std::sync::Arc;

use serde::Serialize;
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::params;
use tokio::time::Instant;

use super::codec::encode;
use super::memtypes::{RecentMeta, RequestUsage, Snapshot};
use crate::storage::statedb::{StateDb, Tx};

pub use catalog::{CATALOG_SESSIONS_PER_OWNER, CatalogTouch, touch_session_catalog};
pub use commit::{CommitParams, CompactedBatch, SEGMENTS_MAX_LEN};
pub use error::ContextError;

pub const DEFAULT_RECENT_EMERGENCY_CEILING: i64 = 400;

#[cfg_attr(test, derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppendParams {
    pub sid: String,
    pub room_id: String,
    pub user_id: String,
    pub idempotency_key: String,
    pub prompt: String,
    pub answer: String,
    pub usage: RequestUsage,
    pub model: String,
    pub ttl_seconds: i64,
    pub persona: Option<String>,
}

pub struct Repository {
    pub(in crate::session) db: Arc<StateDb>,
    recent_emergency_ceiling: i64,
}

impl Repository {
    pub const fn new(db: Arc<StateDb>, recent_emergency_ceiling: i64) -> Self {
        let recent_emergency_ceiling = if recent_emergency_ceiling > 0 {
            recent_emergency_ceiling
        } else {
            DEFAULT_RECENT_EMERGENCY_CEILING
        };
        Self {
            db,
            recent_emergency_ceiling,
        }
    }

    pub async fn append_exchange(
        &self,
        mut params: AppendParams,
        deadline: Option<Instant>,
    ) -> Result<bool, ContextError> {
        params.idempotency_key = params.idempotency_key.trim().to_owned();
        let ceiling = self.recent_emergency_ceiling;
        let sid = params.sid.clone();
        self.mutate(sid, deadline, move |tx| {
            append::append(tx, &params, ceiling, append::Receipt::Exchange)
        })
        .await
    }

    pub(in crate::session) fn append_turn(
        &self,
        tx: &Tx<'_>,
        params: &AppendParams,
    ) -> Result<(), ContextError> {
        tx.execute(
            queries::DELETE_EXPIRED_PARTS,
            params![params.sid, tx.now_ms()],
        )
        .map_err(|source| ContextError::sql(&source))?;
        if !append::append(
            tx,
            params,
            self.recent_emergency_ceiling,
            append::Receipt::Turn,
        )? {
            remove_applied(tx, &params.sid, &params.idempotency_key)?;
        }
        Ok(())
    }

    pub async fn commit_compaction(
        &self,
        params: CommitParams,
        deadline: Option<Instant>,
    ) -> Result<(), ContextError> {
        params.check()?;
        let sid = params.sid.clone();
        self.mutate(sid, deadline, move |tx| commit::commit(tx, &params))
            .await
    }

    pub async fn load(&self, sid: &str) -> Result<Snapshot, ContextError> {
        let sid = sid.to_owned();
        self.db
            .read(move |connection| load::load(connection, &sid))
            .await
    }

    pub(in crate::session) async fn budget_metadata(
        &self,
        sid: &str,
    ) -> Result<(RecentMeta, i64), ContextError> {
        let sid = sid.to_owned();
        self.db
            .read(move |connection| load::budget_metadata(connection, &sid))
            .await
    }

    pub async fn load_recent_meta(&self, sid: &str) -> Result<RecentMeta, ContextError> {
        let sid = sid.to_owned();
        self.db
            .read(move |connection| load::load_recent_meta(connection, &sid))
            .await
    }

    pub async fn remove_applied_exchange(
        &self,
        sid: &str,
        key: &str,
        deadline: Option<Instant>,
    ) -> Result<(), ContextError> {
        let (sid, key) = (sid.to_owned(), key.trim().to_owned());
        self.mutate(sid.clone(), deadline, move |tx| {
            remove_applied(tx, &sid, &key)
        })
        .await
    }

    async fn mutate<T, F>(
        &self,
        sid: String,
        deadline: Option<Instant>,
        apply: F,
    ) -> Result<T, ContextError>
    where
        F: FnOnce(&Tx<'_>) -> Result<T, ContextError> + Send + 'static,
        T: Send + 'static,
    {
        let options = WriteOptions {
            deadline,
            ..WriteOptions::default()
        };
        self.db
            .write(options, move |tx| {
                tx.execute(queries::DELETE_EXPIRED_PARTS, params![sid, tx.now_ms()])
                    .map_err(|source| ContextError::sql(&source))?;
                apply(tx)
            })
            .await
            .map_err(ContextError::from_write)
    }
}

fn remove_applied(tx: &Tx<'_>, sid: &str, key: &str) -> Result<(), ContextError> {
    if key.is_empty() {
        return Ok(());
    }
    let sql = |source| ContextError::sql(&source);
    tx.execute(queries::DELETE_APPLIED_EXCHANGE_ITEM, params![sid, key])
        .map_err(sql)?;
    tx.execute(queries::DELETE_APPLIED_EXCHANGE_PART, params![sid])
        .map(drop)
        .map_err(sql)
}

pub fn prune_expired(tx: &Tx<'_>, limit: usize) -> Result<usize, ContextError> {
    if limit == 0 {
        return Ok(0);
    }
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    tx.execute(queries::PRUNE_CONTEXT_PARTS, params![limit, tx.now_ms()])
        .map_err(|source| ContextError::sql(&source))
}

fn save_part(tx: &Tx<'_>, sid: &str, part: &str, body: &str) -> Result<(), ContextError> {
    tx.execute(queries::SAVE_PART, params![sid, part, body])
        .map(drop)
        .map_err(|source| ContextError::sql(&source))
}

fn save_json_part<T: Serialize>(
    tx: &Tx<'_>,
    sid: &str,
    part: &str,
    value: &T,
) -> Result<(), ContextError> {
    let body = encode(value).map_err(|_| ContextError::Unsupported)?;
    save_part(tx, sid, part, &body)
}

fn refresh_expiry(tx: &Tx<'_>, sid: &str, seconds: i64) -> Result<(), ContextError> {
    tx.execute(queries::REFRESH_EXPIRY, params![sid, seconds, tx.now_ms()])
        .map(drop)
        .map_err(|source| ContextError::sql(&source))
}
