mod delivery;
mod notices;

pub(super) use notices::{NoticeSet, PriorNotices};

pub(super) use delivery::{Delivery, DeliveryChange, PendingDelivery, Receipt, Resume};

use std::fmt;
use std::sync::Arc;

use chatbot_state::storage::delivery::{REBASE_CURSOR, STORE_CURSOR};
use chatbot_state::storage::statedb::StateDb;
use sqlitedb::rusqlite::{self, OptionalExtension, params};
use sqlitedb::{WriteError, WriteOptions};
use tokio::time::Instant;

use super::Scope;

const LOAD_SQL: &str = include_str!("queries/load_cursor.sql");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorWrite {
    Advance,
    Rebase,
}

impl CursorWrite {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Advance => "advance",
            Self::Rebase => "rebase",
        }
    }

    const fn sql(self) -> &'static str {
        match self {
            Self::Advance => STORE_CURSOR,
            Self::Rebase => REBASE_CURSOR,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorUpdate {
    pub scope: Scope,
    pub cursor: i64,
    pub kind: CursorWrite,
}

#[derive(Debug)]
pub enum CursorError {
    Read(sqlitedb::Error),
    Select(rusqlite::Error),
    Write(CursorWrite, WriteError<rusqlite::Error>),
    Delivery(WriteError<rusqlite::Error>),
}

impl From<sqlitedb::Error> for CursorError {
    fn from(source: sqlitedb::Error) -> Self {
        Self::Read(source)
    }
}

impl fmt::Display for CursorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(_) | Self::Select(_) => formatter.write_str("select chat_summary_cursors"),
            Self::Delivery(_) => formatter.write_str("persist chat summary delivery"),
            Self::Write(CursorWrite::Advance, _) => {
                formatter.write_str("store cursor: upsert chat_summary_cursors")
            }
            Self::Write(CursorWrite::Rebase, _) => {
                formatter.write_str("rebase cursor: rebase chat_summary_cursors")
            }
        }
    }
}

impl std::error::Error for CursorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(source) => Some(source),
            Self::Select(source) => Some(source),
            Self::Write(_, source) | Self::Delivery(source) => Some(source),
        }
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub cursor: i64,
    pub revision: i64,
}

#[derive(Clone)]
pub struct SummaryCursors {
    db: Arc<StateDb>,
}

impl SummaryCursors {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self { db }
    }

    pub async fn load(&self, scope: &Scope) -> Result<Option<i64>, CursorError> {
        Ok(self.snapshot(scope).await?.map(|value| value.cursor))
    }

    pub(super) async fn snapshot(&self, scope: &Scope) -> Result<Option<Snapshot>, CursorError> {
        if !scope.is_addressable() {
            return Ok(None);
        }
        let key = owned_key(scope);
        self.db
            .read(move |connection| {
                connection
                    .query_row(LOAD_SQL, params![key.0, key.1, key.2], |row| {
                        Ok(Snapshot {
                            cursor: row.get(0)?,
                            revision: row.get(1)?,
                        })
                    })
                    .optional()
                    .map_err(CursorError::Select)
            })
            .await
    }

    pub async fn write(&self, update: &CursorUpdate, deadline: Instant) -> Result<(), CursorError> {
        let (kind, cursor) = (update.kind, update.cursor);
        if !update.scope.is_addressable() || cursor <= 0 {
            return Ok(());
        }
        let key = owned_key(&update.scope);
        self.db
            .write(write_options(deadline), move |tx| {
                tx.execute(
                    kind.sql(),
                    params![key.0, key.1, key.2, cursor, tx.now_ms()],
                )
                .map(drop)
            })
            .await
            .map_err(|source| CursorError::Write(kind, source))
    }
}

fn owned_key(scope: &Scope) -> (String, String, String) {
    (
        scope.room_id().to_owned(),
        scope.user_id().to_owned(),
        scope.thread_id().to_owned(),
    )
}

fn write_options(deadline: Instant) -> WriteOptions {
    WriteOptions {
        deadline: Some(deadline),
        ..WriteOptions::default()
    }
}
