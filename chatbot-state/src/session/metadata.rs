use std::sync::Arc;
use std::time::SystemTime;

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{self, OptionalExtension, Row, params};
use tokio::time::Instant;

use super::error::SessionError;
use super::memoryv2::memtypes::Timestamp;
use super::queries::{
    COUNT_PINNED, DELETE_SESSION_PARTS, GET_METADATA_BY_SEQ, GET_METADATA_BY_SESSION_IDS,
    INCREMENT_TURN_COUNT, INSERT_TURN_APPLICATION, NEXT_SEQ, PRUNE_TURN_APPLICATIONS_BEFORE,
    RESET_TURN_COUNT, TURN_TARGET_EXISTS, UPSERT_METADATA,
};
use super::{SessionOwner, write};
use crate::storage::statedb::{StateDb, Tx, unix_ms};

const PREVIEW_MAX_CHARS: usize = 40;

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMetadata {
    pub session_id: String,
    pub room_id: String,
    pub user_id: String,
    pub thread_id: String,
    pub seq: i64,
    pub preview: String,
    pub turn_count: i64,
    pub pinned: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnApplication<'a> {
    pub session_id: &'a str,
    pub canonical_message_id: &'a str,
    pub preview: &'a str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnCountApplyResult {
    pub session_found: bool,
    pub applied: bool,
}

pub struct MetadataRepo {
    pub(super) db: Arc<StateDb>,
}

impl MetadataRepo {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self { db }
    }

    pub async fn upsert(
        &self,
        meta: &SessionMetadata,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        let meta = meta.clone();
        write(&self.db, deadline, move |tx| insert_metadata(tx, &meta)).await
    }

    pub async fn get_by_session_ids(
        &self,
        session_ids: &[String],
    ) -> Result<Vec<SessionMetadata>, SessionError> {
        if session_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = session_ids.to_vec();
        let now = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| metadata_by_ids(connection, &ids, now))
            .await
    }

    pub async fn get_by_seq(
        &self,
        owner: SessionOwner<'_>,
        seq: i64,
    ) -> Result<SessionMetadata, SessionError> {
        let [room_id, user_id] = owner.owned();
        let now = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                connection
                    .query_row(
                        GET_METADATA_BY_SEQ,
                        params![room_id, user_id, seq, now],
                        metadata_row,
                    )
                    .optional()
                    .map_err(|source| SessionError::sql(&source))
            })
            .await?
            .ok_or(SessionError::MetadataNotFound)
    }

    pub async fn next_seq(
        &self,
        owner: SessionOwner<'_>,
        deadline: Option<Instant>,
    ) -> Result<i64, SessionError> {
        let [room_id, user_id] = owner.trimmed();
        if room_id.is_empty() || user_id.is_empty() {
            return Err(SessionError::IdentityRequired);
        }
        write(&self.db, deadline, move |tx| {
            allocate_seq(tx, SessionOwner::new(&room_id, &user_id))
        })
        .await
    }

    pub async fn increment_turn_count_once(
        &self,
        application: TurnApplication<'_>,
        options: WriteOptions,
    ) -> Result<TurnCountApplyResult, SessionError> {
        let session_id = application.session_id.trim().to_owned();
        let message_id = application.canonical_message_id.trim().to_owned();
        if session_id.is_empty() || message_id.is_empty() {
            return Err(SessionError::IdentityRequired);
        }
        let preview = truncate_preview(application.preview);
        self.db
            .write(options, move |tx| {
                increment_turn_count_once(tx, &session_id, &message_id, &preview)
            })
            .await
            .map_err(SessionError::from_write)
    }

    pub async fn reset_turn_count(
        &self,
        session_id: &str,
        deadline: Option<Instant>,
    ) -> Result<(), SessionError> {
        let session_id = session_id.to_owned();
        write(&self.db, deadline, move |tx| {
            tx.execute(RESET_TURN_COUNT, params![session_id, tx.now_ms()])
                .map(drop)
                .map_err(|source| SessionError::sql(&source))
        })
        .await
    }

    pub async fn count_pinned(&self, owner: SessionOwner<'_>) -> Result<i64, SessionError> {
        let [room_id, user_id] = owner.owned();
        let now = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                connection
                    .query_row(COUNT_PINNED, params![room_id, user_id, now], |row| {
                        row.get(0)
                    })
                    .map_err(|source| SessionError::sql(&source))
            })
            .await
    }
}

pub fn turn_applied(tx: &Tx<'_>, session_id: &str, message_id: &str) -> Result<bool, SessionError> {
    let recorded = tx
        .query_row(
            include_str!("queries/turn_application_owner.sql"),
            [message_id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|source| SessionError::sql(&source))?;
    match recorded {
        None => Ok(false),
        Some(owner) if owner == session_id => Ok(true),
        Some(_) => Err(SessionError::PublicationBlocked),
    }
}

pub(super) fn increment_turn_count_once(
    tx: &Tx<'_>,
    session_id: &str,
    message_id: &str,
    preview: &str,
) -> Result<TurnCountApplyResult, SessionError> {
    let sql = |source| SessionError::sql(&source);
    let session_found: bool = tx
        .query_row(TURN_TARGET_EXISTS, params![session_id], |row| row.get(0))
        .map_err(sql)?;
    if !session_found {
        return Ok(TurnCountApplyResult::default());
    }
    let now = tx.now_ms();
    let inserted = tx
        .execute(
            INSERT_TURN_APPLICATION,
            params![session_id, message_id, now],
        )
        .map_err(sql)?;
    if inserted == 0 {
        turn_applied(tx, session_id, message_id)?;
        return Ok(TurnCountApplyResult {
            session_found,
            applied: false,
        });
    }
    tx.execute(INCREMENT_TURN_COUNT, params![session_id, preview, now])
        .map_err(sql)?;
    Ok(TurnCountApplyResult {
        session_found,
        applied: true,
    })
}

pub fn insert_metadata(tx: &Tx<'_>, meta: &SessionMetadata) -> Result<(), SessionError> {
    let now = tx.now_ms();
    let args = params![
        meta.session_id,
        meta.room_id,
        meta.user_id,
        meta.thread_id,
        meta.seq,
        meta.preview,
        meta.turn_count,
        meta.pinned,
        stamp_millis(meta.created_at, now),
        stamp_millis(meta.updated_at, now)
    ];
    let upserted = tx
        .execute(UPSERT_METADATA, args)
        .map_err(|source| SessionError::binding_sql(&source))?;
    (upserted == 1)
        .then_some(())
        .ok_or(SessionError::PublicationBlocked)
}

pub fn reset_session_memory(tx: &Tx<'_>, session_id: &str) -> Result<(), SessionError> {
    let sql = |source| SessionError::sql(&source);
    let pending: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM question_reply_outbox WHERE active_session_id = ?1 AND active_session_id <> '' AND state IN ('staged', 'delivered'))",
        [session_id],
        |row| row.get(0),
    ).map_err(sql)?;
    if pending {
        return Err(SessionError::RepliesPending);
    }
    tx.execute(DELETE_SESSION_PARTS, params![session_id])
        .map_err(sql)?;
    tx.execute(RESET_TURN_COUNT, params![session_id, tx.now_ms()])
        .map(drop)
        .map_err(sql)
}

pub fn allocate_seq(tx: &Tx<'_>, owner: SessionOwner<'_>) -> Result<i64, SessionError> {
    let [room_id, user_id] = owner.trimmed();
    if room_id.is_empty() || user_id.is_empty() {
        return Err(SessionError::IdentityRequired);
    }
    tx.query_row(NEXT_SEQ, params![room_id, user_id], |row| row.get(0))
        .map_err(|source| SessionError::sql(&source))
}

pub async fn prune_turn_applications_before(
    db: &StateDb,
    before: SystemTime,
    limit: usize,
    deadline: Option<Instant>,
) -> Result<usize, SessionError> {
    let before = unix_ms(before);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    write(db, deadline, move |tx| {
        tx.execute(PRUNE_TURN_APPLICATIONS_BEFORE, params![before, limit])
            .map_err(|source| SessionError::sql(&source))
    })
    .await
}

pub fn metadata_by_ids(
    connection: &rusqlite::Connection,
    session_ids: &[String],
    now: i64,
) -> Result<Vec<SessionMetadata>, SessionError> {
    let sql = |source| SessionError::sql(&source);
    let ids = serde_json::Value::from(session_ids).to_string();
    let mut statement = connection
        .prepare_cached(GET_METADATA_BY_SESSION_IDS)
        .map_err(sql)?;
    let rows = statement
        .query_map(params![ids, now], metadata_row)
        .map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

pub(super) fn metadata_row(row: &Row<'_>) -> rusqlite::Result<SessionMetadata> {
    Ok(SessionMetadata {
        session_id: row.get(0)?,
        room_id: row.get(1)?,
        user_id: row.get(2)?,
        thread_id: row.get(3)?,
        seq: row.get(4)?,
        preview: row.get(5)?,
        turn_count: row.get(6)?,
        pinned: row.get(7)?,
        created_at: millis_column(row, 8)?,
        updated_at: millis_column(row, 9)?,
    })
}

fn millis_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Timestamp> {
    let millis: i64 = row.get(index)?;
    Timestamp::from_unix_millis(millis)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(index, millis))
}

fn stamp_millis(at: Timestamp, now: i64) -> i64 {
    if at.is_zero() { now } else { at.unix_millis() }
}

pub(super) fn truncate_preview(preview: &str) -> String {
    preview.trim().chars().take(PREVIEW_MAX_CHARS).collect()
}
