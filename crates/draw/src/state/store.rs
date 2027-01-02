use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_features::types::{ImageDownloadResult, MessageContext};
use chatbot_platform::digest::{sha256, sha256_hex, sha256_parts};
use chatbot_quota::DrawOperation;
use chatbot_state::storage::draw_context::{
    StateError,
    record::{Decoded, RecordMeta, decode, encode_metadata},
};
use chatbot_state::storage::draw_context::{check_coordinates, check_image, limit, scope_keys};
use chatbot_state::storage::statedb::{StateDb, Tx, duration_ms, unix_ms};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{Connection, Row, params};
use tokio_util::bytes::Bytes;

pub const STATE_TTL: Duration = Duration::from_hours(24);

pub(super) const MAX_STORE_KEYS: usize = 2;

pub(super) const MAX_USER_RECORDS: usize = 8;

pub(super) const MAX_USER_ENCODED_BYTES: usize = 112 << 20;

pub(super) const MAX_RECORDS: usize = 2000;

pub(super) const MAX_TOTAL_ENCODED_BYTES: usize = 256 << 20;

const INSERT_BLOB: &str = include_str!("queries/insert_draw_blob.sql");
const UPSERT: &str = include_str!("queries/upsert_draw_state.sql");
const PRUNE_ORPHANS: &str = include_str!("queries/prune_orphan_draw_blobs.sql");
const RECENT_EXISTS: &str = include_str!("queries/recent_draw_state_exists.sql");
const USAGE: &str = include_str!("queries/draw_state_usage.sql");
const GET: &str = include_str!("queries/get_draw_state.sql");
const READ_IMAGE: &str = include_str!("queries/read_draw_image.sql");
const PRUNE: &str = include_str!("queries/prune_draw_state.sql");

pub struct StateStore {
    db: Arc<StateDb>,
    clock: fn() -> SystemTime,
}

struct Prepared {
    scopes: String,
    blob_id: [u8; 32],
    owner: [u8; 32],
    image_data: Bytes,
    mime_type: String,
    metadata_json: Vec<u8>,
}

impl Prepared {
    async fn encode(
        state: ImageState,
        meta: &MessageContext,
        now: SystemTime,
    ) -> Result<Self, StateError> {
        let meta = RecordMeta::from(meta);
        tokio::task::spawn_blocking(move || prepare(state, meta, now))
            .await
            .map_err(|_| StateError::Encoding)?
    }

    const fn stored_bytes(&self) -> usize {
        self.image_data
            .len()
            .saturating_add(self.metadata_json.len())
    }
}

#[derive(Default)]
struct Usage {
    records: usize,
    bytes: usize,
    user_records: usize,
    user_bytes: usize,
}

impl StateStore {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self {
            db,
            clock: SystemTime::now,
        }
    }

    #[must_use]
    pub const fn with_clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    pub async fn store(&self, state: ImageState, meta: &MessageContext) -> Result<(), StateError> {
        let now = (self.clock)();
        let prepared = Prepared::encode(state, meta, now).await?;
        let clock = self.clock;
        self.db
            .write(WriteOptions::default(), move |tx| {
                upsert(tx, &prepared, now, clock())
            })
            .await
            .map_err(StateError::from_write)
    }

    pub(crate) async fn store_handoff(
        &self,
        state: ImageState,
        meta: &MessageContext,
        operation: &DrawOperation,
    ) -> Result<(), StateError> {
        let now = (self.clock)();
        let deadline = tokio::time::Instant::now() + super::super::limits::DEPENDENCY_TIMEOUT;
        let prepared = Prepared::encode(state, meta, now).await?;
        let (meta, operation, clock) = (meta.clone(), operation.clone(), self.clock);
        let options = WriteOptions {
            deadline: Some(deadline),
            ..WriteOptions::default()
        };
        self.db
            .write(options, move |tx| {
                if !operation
                    .owns_session(tx, &meta)
                    .map_err(|error| StateError::Claim(Box::new(error)))?
                {
                    return Err(StateError::Invalid("draw operation no longer owns session"));
                }
                upsert(tx, &prepared, now, clock())
            })
            .await
            .map_err(StateError::from_write)
    }

    pub async fn get(&self, meta: &MessageContext) -> Result<Option<ImageState>, StateError> {
        let keys = scope_keys(meta)?;
        let scopes = scope_ids(&keys);
        let now = (self.clock)();
        self.db
            .read(move |connection| select(connection, &scopes, &keys, now))
            .await
    }
}

fn prepare(state: ImageState, meta: RecordMeta, now: SystemTime) -> Result<Prepared, StateError> {
    check_image(state.image.data.len(), &state.image.mime_type)?;
    check_coordinates(&meta)?;
    let keys = scope_keys(&meta)?;
    limit("store key count", keys.len(), MAX_STORE_KEYS)?;
    let scopes = scope_ids(&keys);
    let owner = sha256(meta.user_id.trim().as_bytes());
    let mime_type = state.image.mime_type.trim().to_owned();
    let metadata_json = encode_metadata(&state.prompt, state.edit_count, meta, now)?;
    let blob_id = sha256_parts(&[
        &owner,
        scopes.as_bytes(),
        mime_type.as_bytes(),
        &metadata_json,
        &state.image.data,
    ]);
    Ok(Prepared {
        scopes,
        blob_id,
        owner,
        image_data: state.image.data,
        mime_type,
        metadata_json,
    })
}

pub(super) fn scope_ids(keys: &[String]) -> String {
    let ids: Vec<String> = keys.iter().map(|key| sha256_hex(key.as_bytes())).collect();
    serde_json::Value::from(ids).to_string()
}

fn upsert(
    tx: &Tx<'_>,
    prepared: &Prepared,
    now: SystemTime,
    admitted: SystemTime,
) -> Result<(), StateError> {
    let (now, admitted) = (unix_ms(now), unix_ms(admitted));
    let stale: bool = tx
        .query_row(
            RECENT_EXISTS,
            params![prepared.scopes, now, admitted],
            |row| row.get(0),
        )
        .map_err(StateError::sql("read recent draw state"))?;
    if stale {
        return Ok(());
    }
    check_capacity(&usage(tx, prepared, admitted)?, prepared)?;
    let expires = now + duration_ms(STATE_TTL);
    tx.execute(
        INSERT_BLOB,
        params![
            prepared.blob_id,
            prepared.owner,
            prepared.image_data.as_ref(),
            prepared.mime_type,
            prepared.metadata_json,
            now,
            expires,
            expires
        ],
    )
    .map_err(StateError::sql("insert draw state blob"))?;
    tx.execute(
        UPSERT,
        params![
            prepared.scopes,
            prepared.blob_id,
            prepared.owner,
            now,
            expires,
            expires
        ],
    )
    .map_err(StateError::sql("upsert draw state scopes"))?;
    tx.execute(PRUNE_ORPHANS, [])
        .map(drop)
        .map_err(StateError::sql("prune orphan draw state blobs"))
}

fn usage(tx: &Tx<'_>, prepared: &Prepared, admitted: i64) -> Result<Usage, StateError> {
    let count = |value: i64| usize::try_from(value).unwrap_or(usize::MAX);
    tx.query_row(
        USAGE,
        params![prepared.scopes, prepared.owner, admitted],
        |row| {
            Ok(Usage {
                records: count(row.get(0)?),
                bytes: count(row.get(1)?),
                user_records: count(row.get(2)?),
                user_bytes: count(row.get(3)?),
            })
        },
    )
    .map_err(StateError::sql("read draw state usage"))
}

fn check_capacity(usage: &Usage, prepared: &Prepared) -> Result<(), StateError> {
    let bytes = prepared.stored_bytes();
    limit(
        "global record count",
        usage.records.saturating_add(1),
        MAX_RECORDS,
    )?;
    limit(
        "global encoded bytes",
        usage.bytes.saturating_add(bytes),
        MAX_TOTAL_ENCODED_BYTES,
    )?;
    limit(
        "user record count",
        usage.user_records.saturating_add(1),
        MAX_USER_RECORDS,
    )?;
    limit(
        "user encoded bytes",
        usage.user_bytes.saturating_add(bytes),
        MAX_USER_ENCODED_BYTES,
    )
}

fn select(
    connection: &Connection,
    scopes: &str,
    keys: &[String],
    now: SystemTime,
) -> Result<Option<ImageState>, StateError> {
    let snapshot = connection
        .unchecked_transaction()
        .map_err(StateError::sql("begin draw state snapshot"))?;
    let candidates = Candidates::read(&snapshot, scopes, keys, now)?;
    let image = candidates.finish(&snapshot)?;
    snapshot
        .commit()
        .map_err(StateError::sql("finish draw state snapshot"))?;
    Ok(image)
}

struct Candidate {
    record: Decoded,
    mime_type: String,
    keys: Vec<String>,
}

impl Candidate {
    fn read(row: &Row<'_>, now: SystemTime) -> Result<Option<Self>, StateError> {
        let length: i64 = row.get(2).map_err(StateError::sql("read draw state"))?;
        let mime_type: String = row.get(3).map_err(StateError::sql("read draw state"))?;
        let metadata_json: Vec<u8> = row.get(4).map_err(StateError::sql("read draw state"))?;
        let Ok(length) = usize::try_from(length) else {
            return Ok(None);
        };
        let Ok(record) = decode(length, &mime_type, &metadata_json, now) else {
            return Ok(None);
        };
        let Ok(keys) = scope_keys(&record.meta) else {
            return Ok(None);
        };
        Ok(Some(Self {
            record,
            mime_type,
            keys,
        }))
    }

    fn image(self, connection: &Connection, id: &[u8]) -> Result<ImageState, StateError> {
        let data: Vec<u8> = connection
            .query_row(READ_IMAGE, [id], |row| row.get(0))
            .map_err(StateError::sql("read draw image"))?;
        Ok(ImageState {
            prompt: self.record.prompt,
            edit_count: self.record.edit_count,
            stored_at: self.record.stored_at,
            image: ImageDownloadResult {
                data: Bytes::from(data),
                mime_type: self.mime_type.trim().to_owned(),
            },
        })
    }
}

struct Cached {
    id: Vec<u8>,
    candidate: Option<Candidate>,
}

#[derive(Default)]
pub(super) struct Candidates {
    found: Option<(SystemTime, usize)>,
    cached: Vec<Cached>,
    invalid: usize,
}

impl Candidates {
    pub(super) fn read(
        snapshot: &sqlitedb::rusqlite::Transaction<'_>,
        scopes: &str,
        keys: &[String],
        now: SystemTime,
    ) -> Result<Self, StateError> {
        let mut statement = snapshot
            .prepare_cached(GET)
            .map_err(StateError::sql("read draw state"))?;
        let mut rows = statement
            .query(params![scopes, unix_ms(now)])
            .map_err(StateError::sql("read draw state"))?;
        let mut candidates = Self::default();
        while let Some(row) = rows.next().map_err(StateError::sql("read draw state"))? {
            let ordinal: i64 = row.get(0).map_err(StateError::sql("read draw state"))?;
            match usize::try_from(ordinal - 1)
                .ok()
                .and_then(|index| keys.get(index))
            {
                Some(key) => candidates.consider_row(row, key, now)?,
                None => candidates.invalid += 1,
            }
        }
        Ok(candidates)
    }

    fn consider_row(
        &mut self,
        row: &Row<'_>,
        key: &str,
        now: SystemTime,
    ) -> Result<(), StateError> {
        let blob_id: Vec<u8> = row.get(1).map_err(StateError::sql("read draw state"))?;
        let index = if let Some(index) = self.cached.iter().position(|entry| entry.id == blob_id) {
            index
        } else {
            self.cached.push(Cached {
                id: blob_id,
                candidate: Candidate::read(row, now)?,
            });
            self.cached.len() - 1
        };
        let Some(candidate) = &self.cached[index].candidate else {
            self.invalid += 1;
            return Ok(());
        };
        let stored = candidate.record.stored_at;
        if now.duration_since(stored).unwrap_or_default() > STATE_TTL {
            return Ok(());
        }
        if !candidate.keys.iter().any(|scope| scope == key) {
            self.invalid += 1;
            return Ok(());
        }
        let at = stored.min(now);
        if self.found.is_none_or(|(found, _)| at > found) {
            self.found = Some((at, index));
        }
        Ok(())
    }

    pub(super) fn finish(
        mut self,
        connection: &sqlitedb::rusqlite::Transaction<'_>,
    ) -> Result<Option<ImageState>, StateError> {
        let Some((_, index)) = self.found else {
            return if self.invalid > 0 {
                Err(StateError::NoValidCandidate(self.invalid))
            } else {
                Ok(None)
            };
        };
        if self.invalid > 0 {
            tracing::warn!(
                count = self.invalid,
                "draw_state_invalid_candidates_ignored"
            );
        }
        let Cached { id, candidate } = self.cached.swap_remove(index);
        let candidate = candidate.ok_or(StateError::NoValidCandidate(self.invalid))?;
        candidate.image(connection, &id).map(Some)
    }
}

pub fn prune_expired(tx: &Tx<'_>, limit: usize) -> Result<usize, StateError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    tx.execute(PRUNE, params![limit, tx.now_ms()])
        .map_err(StateError::sql("prune draw state"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageState {
    pub prompt: String,
    pub image: ImageDownloadResult,
    pub edit_count: u32,
    pub stored_at: SystemTime,
}
