mod error;
mod record;
mod snapshot;
mod stamp;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use chatbot_features::media::ImageSource;
use chatbot_features::types::MessageContext;
use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{OptionalExtension, params};
use time::OffsetDateTime;

pub use self::error::ObservedError;
pub use self::record::Record;
pub use self::snapshot::{AnchorKeyUnavailable, MessageSnapshot, key, lookup_key, store_key};
pub use chatbot_platform::key::escape_key_part;

pub const TTL: Duration = Duration::from_hours(72);
pub const KEY_PREFIX: &str = "bot:observed:image:v2:{records}:";
const DEFAULT_RECORD_CAPACITY: i64 = 10_000;
const MAX_IMAGE_CLOCK_SKEW: Duration = Duration::from_mins(2);

const UPSERT_SQL: &str = include_str!("observed/queries/upsert_observed.sql");
const TRIM_SQL: &str = include_str!("observed/queries/trim_observed_sources.sql");
const GET_SQL: &str = include_str!("observed/queries/get_observed_sources.sql");
const PRUNE_SQL: &str = include_str!("observed/queries/prune_observed.sql");

pub struct StateStore {
    db: Arc<StateDb>,
    ttl: Duration,
    max_records: i64,
}

struct UpsertRow {
    key: String,
    payload: String,
    now_ms: i64,
    expires_ms: i64,
    max_records: i64,
}

fn scope_id(key: &str) -> Vec<u8> {
    digest(&SHA256, key.as_bytes()).as_ref().to_vec()
}

fn timestamp(now: SystemTime) -> Option<OffsetDateTime> {
    let nanos = match now.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).ok()?,
        Err(before) => -i128::try_from(before.duration().as_nanos()).ok()?,
    };
    OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
}

impl StateStore {
    pub const fn new(db: Arc<StateDb>, ttl: Duration) -> Self {
        Self {
            db,
            ttl: if ttl.is_zero() { TTL } else { ttl },
            max_records: DEFAULT_RECORD_CAPACITY,
        }
    }

    pub async fn store_sources(
        &self,
        meta: &MessageContext,
        sources: &[ImageSource],
    ) -> Result<(), ObservedError> {
        self.store_sources_at(meta, sources, SystemTime::now())
            .await
    }

    pub async fn store_sources_at(
        &self,
        meta: &MessageContext,
        sources: &[ImageSource],
        now: SystemTime,
    ) -> Result<(), ObservedError> {
        let key = store_key(meta)?;
        let stamp = timestamp(now).ok_or(ObservedError::ClockOutOfRange)?;
        let record = Record::new(sources, meta, stamp)?;
        let row = UpsertRow {
            key,
            payload: record.encode()?,
            now_ms: unix_ms(now),
            expires_ms: now.checked_add(self.ttl).map_or(i64::MAX, unix_ms),
            max_records: self.max_records,
        };
        self.db
            .write(WriteOptions::default(), move |tx| upsert(tx, &row))
            .await
            .map_err(ObservedError::from_write)
    }

    pub async fn get_sources(
        &self,
        meta: &MessageContext,
    ) -> Result<Option<Vec<ImageSource>>, ObservedError> {
        self.get_sources_at(meta, SystemTime::now()).await
    }

    pub async fn get_sources_at(
        &self,
        meta: &MessageContext,
        now: SystemTime,
    ) -> Result<Option<Vec<ImageSource>>, ObservedError> {
        let key = lookup_key(meta)?;
        let stamp = timestamp(now).ok_or(ObservedError::ClockOutOfRange)?;
        let scope = scope_id(&key);
        let now_ms = unix_ms(now);
        let payload = self
            .db
            .read(move |connection| {
                connection
                    .query_row(GET_SQL, params![scope, now_ms], |row| {
                        row.get::<_, Vec<u8>>(0)
                    })
                    .optional()
                    .map_err(ObservedError::sql("get observed image"))
            })
            .await?;
        let Some(payload) = payload else {
            return Ok(None);
        };
        let record = std::str::from_utf8(&payload)
            .ok()
            .and_then(Record::decode)
            .ok_or(ObservedError::InvalidSource)?;
        let stored_at = record.validate_scope(&key, stamp)?;
        if stamp - stored_at > self.ttl {
            return Ok(None);
        }
        Ok(Some(record.sources))
    }
}

fn upsert(tx: &Tx<'_>, row: &UpsertRow) -> Result<(), ObservedError> {
    let values = params![
        row.key.as_bytes(),
        scope_id(&row.key),
        row.payload.as_bytes(),
        row.now_ms,
        row.now_ms,
        row.expires_ms,
        row.expires_ms,
    ];
    tx.execute(UPSERT_SQL, values)
        .map_err(ObservedError::sql("upsert observed image"))?;
    tx.execute(TRIM_SQL, params![row.now_ms, row.max_records])
        .map_err(ObservedError::sql("trim observed images"))?;
    Ok(())
}

pub fn prune_expired(tx: &Tx<'_>, limit: usize) -> Result<usize, ObservedError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    tx.execute(PRUNE_SQL, params![limit, tx.now_ms()])
        .map_err(ObservedError::sql("prune observed images"))
}
