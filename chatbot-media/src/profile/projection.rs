mod write;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::rusqlite::{self, Connection, Row, params};
use sqlitedb::{WriteError, WriteOptions};
use thiserror::Error;

pub use write::{EventRow, event_rows, source_log_id};

use super::history::{HistoryEntry, NicknameMatch, sort_matches};
use crate::profile::display::normalize_event_timestamp;

const LOOKUP_PROJECTION: &str = include_str!("projection/lookup_projection.sql");
const NEGATIVE_LOOKUP: &str = include_str!("queries/negative_lookup.sql");
const ADVANCE_PROJECTION_HEAD: &str = include_str!("queries/advance_projection_head.sql");
const DELETE_NEGATIVE_QUERIES_BY_ROOM: &str =
    include_str!("queries/delete_negative_queries_by_room.sql");

pub const STATUS_FRESH: &str = "fresh";
pub const PROJECTION_TTL: Duration = Duration::from_mins(5);
pub const NEGATIVE_QUERY_MAX_CHARS: usize = 100;
pub const NEGATIVE_QUERY_ROOM_CAP: i64 = 256;
pub const HISTORY_PER_USER: i64 = 50;
pub const MAX_LOOKUP_ROWS: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSnapshot {
    pub complete: bool,
    pub durable_head: i64,
    pub query: String,
    pub matches: Vec<NicknameMatch>,
}

#[derive(Debug, Error)]
pub enum ProjectionError {
    #[error("nickname projection unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("{0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("nickname projection commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
    #[error("encode projection user scope")]
    Encode(#[source] serde_json::Error),
}

impl ProjectionError {
    const fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }

    fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => {
                Self::Unavailable(source)
            }
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Unavailable(sqlitedb::Error::Deadline),
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }
}

pub trait ProjectionStore: Sync {
    fn lookup(
        &self,
        room_id: &str,
        name: &str,
    ) -> impl Future<Output = Result<Option<Vec<NicknameMatch>>, ProjectionError>> + Send;

    fn negative_lookup(
        &self,
        room_id: &str,
        query: &str,
    ) -> impl Future<Output = Result<bool, ProjectionError>> + Send;

    fn write_through(
        &self,
        room_id: &str,
        snapshot: SearchSnapshot,
    ) -> impl Future<Output = Result<(), ProjectionError>> + Send;
}

#[derive(Clone)]
pub struct NicknameProjection {
    db: Arc<StateDb>,
}

fn scoped(room_id: &str, value: &str) -> Option<(String, String)> {
    let (room_id, value) = (room_id.trim(), value.trim());
    (!room_id.is_empty() && !value.is_empty()).then(|| (room_id.to_owned(), value.to_owned()))
}

impl NicknameProjection {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self { db }
    }

    async fn write<T, F>(&self, apply: F) -> Result<T, ProjectionError>
    where
        F: FnOnce(&Tx<'_>) -> Result<T, ProjectionError> + Send + 'static,
        T: Send + 'static,
    {
        self.db
            .write(WriteOptions::default(), apply)
            .await
            .map_err(ProjectionError::from_write)
    }

    pub async fn advance_head(
        &self,
        room_id: &str,
        source_log_id: i64,
    ) -> Result<(), ProjectionError> {
        let room_id = room_id.trim().to_owned();
        if room_id.is_empty() || source_log_id <= 0 {
            return Ok(());
        }
        self.write(move |tx| {
            tx.execute(
                ADVANCE_PROJECTION_HEAD,
                params![room_id, source_log_id, tx.now_ms()],
            )
            .map_err(ProjectionError::sql("advance projection head"))?;
            tx.execute(DELETE_NEGATIVE_QUERIES_BY_ROOM, [&room_id])
                .map_err(ProjectionError::sql(
                    "clear projection negatives on advance",
                ))?;
            Ok(())
        })
        .await
    }
}

impl ProjectionStore for NicknameProjection {
    async fn lookup(
        &self,
        room_id: &str,
        name: &str,
    ) -> Result<Option<Vec<NicknameMatch>>, ProjectionError> {
        let Some((room_id, name)) = scoped(room_id, name) else {
            return Ok(None);
        };
        let now_ms = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| read_lookup(connection, &room_id, &name, now_ms))
            .await
    }

    async fn negative_lookup(&self, room_id: &str, query: &str) -> Result<bool, ProjectionError> {
        let Some((room_id, query)) = scoped(room_id, query) else {
            return Ok(false);
        };
        let now_ms = unix_ms(SystemTime::now());
        self.db
            .read(move |connection| {
                connection
                    .query_row(NEGATIVE_LOOKUP, params![room_id, query, now_ms], |row| {
                        row.get(0)
                    })
                    .map_err(ProjectionError::sql("nickname projection negative lookup"))
            })
            .await
    }

    async fn write_through(
        &self,
        room_id: &str,
        snapshot: SearchSnapshot,
    ) -> Result<(), ProjectionError> {
        let room_id = room_id.trim().to_owned();
        if room_id.is_empty() || !snapshot.complete {
            return Ok(());
        }
        self.write(move |tx| write::apply(tx, &room_id, &snapshot))
            .await
    }
}

struct LookupRow {
    valid: bool,
    user_id: Option<String>,
    entry: HistoryEntry,
}

impl LookupRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let previous: Option<String> = row.get(2)?;
        let current: Option<String> = row.get(3)?;
        let created_at: Option<i64> = row.get(4)?;
        Ok(Self {
            valid: row.get(0)?,
            user_id: row.get(1)?,
            entry: HistoryEntry::new(
                previous.as_deref().unwrap_or_default(),
                current.as_deref().unwrap_or_default(),
                normalize_event_timestamp(created_at.unwrap_or_default()),
            ),
        })
    }
}

#[derive(Default)]
struct Grouped {
    users: Vec<NicknameMatch>,
    positions: HashMap<String, usize>,
}

impl Grouped {
    fn push(&mut self, row: LookupRow) {
        let Some(user_id) = row
            .user_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let position = *self.positions.entry(user_id.to_owned()).or_insert_with(|| {
            self.users.push(NicknameMatch {
                user_id: user_id.to_owned(),
                ..NicknameMatch::default()
            });
            self.users.len() - 1
        });
        if !row.entry.is_blank() {
            self.users[position].history.push(row.entry);
        }
    }

    fn into_matches(self) -> Vec<NicknameMatch> {
        let mut matches: Vec<NicknameMatch> = self
            .users
            .into_iter()
            .map(|user| NicknameMatch::from_history(user.user_id, user.history))
            .collect();
        sort_matches(&mut matches);
        matches
    }
}

fn read_lookup(
    connection: &Connection,
    room_id: &str,
    name: &str,
    now_ms: i64,
) -> Result<Option<Vec<NicknameMatch>>, ProjectionError> {
    let mut statement = connection
        .prepare_cached(LOOKUP_PROJECTION)
        .map_err(ProjectionError::sql("query projection lookup"))?;
    let rows = statement
        .query_map(
            params![room_id, name, STATUS_FRESH, HISTORY_PER_USER, now_ms],
            LookupRow::read,
        )
        .map_err(ProjectionError::sql("query projection lookup"))?;
    let mut grouped = Grouped::default();
    let mut valid = false;
    for (index, row) in rows.enumerate() {
        if index >= MAX_LOOKUP_ROWS {
            tracing::info!(room = %room_id, rows = index, "nickname_projection_lookup_bounded");
            return Ok(None);
        }
        let row = row.map_err(ProjectionError::sql("scan projection lookup"))?;
        valid = row.valid;
        grouped.push(row);
    }
    Ok(valid.then(|| grouped.into_matches()))
}
