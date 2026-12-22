mod write;

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_state::storage::statedb::{StateDb, Tx, unix_ms};
use sqlitedb::rusqlite::{self, params};
use sqlitedb::{WriteError, WriteOptions};
use thiserror::Error;

use super::history::NicknameMatch;

const NEGATIVE_LOOKUP: &str = include_str!("queries/negative_lookup.sql");
const ADVANCE_PROJECTION_HEAD: &str = include_str!("queries/advance_projection_head.sql");
const DELETE_NEGATIVE_QUERIES_BY_ROOM: &str =
    include_str!("queries/delete_negative_queries_by_room.sql");

pub const NEGATIVE_QUERY_TTL: Duration = Duration::from_mins(5);
pub const NEGATIVE_QUERY_MAX_CHARS: usize = 100;
pub const NEGATIVE_QUERY_ROOM_CAP: i64 = 256;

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
