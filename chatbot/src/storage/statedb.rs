use std::ops::Deref;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thiserror::Error;

use sqlitedb::rusqlite::{self, ErrorCode, OptionalExtension, Params, Row, Transaction, ffi};
use sqlitedb::{Attached, Db, DbPath, Migration, Options, Owner, Role, WriteError, WriteOptions};
use tokio_util::task::TaskTracker;

mod draw_migration;

#[cfg(test)]
mod tests;

const READ_CONNECTIONS: usize = 4;
const CONNECTION_MAX_IDLE: Duration = Duration::from_secs(30);
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const JOURNAL_SIZE_LIMIT: i64 = 64 << 20;
const CHECKPOINT_INTERVAL: Duration = Duration::from_mins(5);
const WRITER_STATEMENT_CACHE_CAPACITY: usize = 256;

const MIGRATIONS: [(&str, &str); 7] = [
    (
        "0001_baseline.sql",
        include_str!("statedb/migrations/0001_baseline.sql"),
    ),
    (
        "0002_question_reply_outbox_active_session.sql",
        include_str!("statedb/migrations/0002_question_reply_outbox_active_session.sql"),
    ),
    (
        "0003_rename_scope_chatbotrs.sql",
        include_str!("statedb/migrations/0003_rename_scope_chatbotrs.sql"),
    ),
    (
        "0004_normalize_draw_image_context.sql",
        include_str!("statedb/migrations/0004_normalize_draw_image_context.sql"),
    ),
    (
        "0005_emoticon_packs.sql",
        include_str!("statedb/migrations/0005_emoticon_packs.sql"),
    ),
    (
        "0006_question_reply_outbox_persona.sql",
        include_str!("statedb/migrations/0006_question_reply_outbox_persona.sql"),
    ),
    (
        "0007_emoticon_command_replies.sql",
        include_str!("statedb/migrations/0007_emoticon_command_replies.sql"),
    ),
];

const RECORD_FRESH_ORIGIN_SQL: &str = include_str!("statedb/queries/record_fresh_origin.sql");
const READ_ORIGIN_SQL: &str = include_str!("statedb/queries/read_origin.sql");

pub const fn options() -> Options {
    Options {
        read_connections: READ_CONNECTIONS,
        connection_max_idle: CONNECTION_MAX_IDLE,
        busy_timeout: BUSY_TIMEOUT,
        journal_size_limit: JOURNAL_SIZE_LIMIT,
        checkpoint_interval: CHECKPOINT_INTERVAL,
    }
}

pub fn migrations() -> Vec<Migration> {
    MIGRATIONS
        .iter()
        .map(|(name, sql)| Migration::from_static(name, sql))
        .collect()
}

pub struct StateDb<R: Role = Owner> {
    db: Db<R>,
    reads: TaskTracker,
}

impl StateDb<Owner> {
    pub async fn open(path: PathBuf) -> Result<Self, sqlitedb::Error> {
        let path = DbPath::try_from(path)?;
        let db = Db::open(path, options()).await?;
        let state = Self::tracking(db);
        let migrated = async {
            draw_migration::prepare(&state).await?;
            state.db.migrate(&migrations()).await?;
            draw_migration::restore(&state).await
        }
        .await;
        if let Err(error) = migrated {
            return Err(match state.close().await {
                Ok(()) => error,
                Err(closing) => sqlitedb::Error::Joined(vec![error, closing]),
            });
        }
        Ok(state)
    }
}

impl StateDb<Attached> {
    pub async fn attach(path: PathBuf) -> Result<Self, sqlitedb::Error> {
        let path = DbPath::try_from(path)?;
        Ok(Self::tracking(
            Db::<Attached>::attach(path, options()).await?,
        ))
    }
}

impl<R: Role> StateDb<R> {
    fn tracking(db: Db<R>) -> Self {
        Self {
            db,
            reads: TaskTracker::new(),
        }
    }

    pub async fn write<T, E, F>(&self, options: WriteOptions, apply: F) -> Result<T, WriteError<E>>
    where
        F: FnOnce(&Tx<'_>) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: Send + 'static,
    {
        self.db
            .write(options, move |transaction| {
                transaction.set_prepared_statement_cache_capacity(WRITER_STATEMENT_CACHE_CAPACITY);
                apply(&Tx {
                    transaction,
                    now: SystemTime::now(),
                })
            })
            .await
    }

    pub async fn read<T, E, F>(&self, read: F) -> Result<T, E>
    where
        F: FnOnce(&rusqlite::Connection) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<sqlitedb::Error> + Send + 'static,
    {
        let running = self.reads.token();
        if self.reads.is_closed() {
            return Err(sqlitedb::Error::Closed.into());
        }
        self.db
            .read(move |connection| {
                let result = read(connection);
                drop(running);
                result
            })
            .await
    }

    pub async fn close(&self) -> Result<(), sqlitedb::Error> {
        self.reads.close();
        self.reads.wait().await;
        self.db.close().await
    }

    pub async fn record_fresh_origin(&self) -> Result<(), WriteError<rusqlite::Error>> {
        self.write(WriteOptions::default(), |tx| {
            tx.execute(RECORD_FRESH_ORIGIN_SQL, [tx.now_ms()]).map(drop)
        })
        .await
    }

    pub async fn read_origin(&self) -> Result<Origin, OriginError> {
        self.read(|connection| {
            connection
                .query_row(READ_ORIGIN_SQL, [], |row| {
                    Ok(Origin {
                        disposition: row.get(0)?,
                        source_target_id: row.get(1)?,
                    })
                })
                .optional()
                .map_err(|source| OriginError::Read(source.into()))?
                .ok_or(OriginError::Missing)
        })
        .await
    }
}

pub struct Tx<'a> {
    transaction: &'a Transaction<'a>,
    now: SystemTime,
}

impl Tx<'_> {
    pub const fn now(&self) -> SystemTime {
        self.now
    }

    pub fn now_ms(&self) -> i64 {
        unix_ms(self.now)
    }

    pub fn execute<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        self.transaction.prepare_cached(sql)?.execute(params)
    }

    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> rusqlite::Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    {
        self.transaction.prepare_cached(sql)?.query_row(params, f)
    }
}

impl<'a> Deref for Tx<'a> {
    type Target = Transaction<'a>;

    fn deref(&self) -> &Self::Target {
        self.transaction
    }
}

pub fn from_unix_ms(ms: i64) -> SystemTime {
    let offset = Duration::from_millis(ms.unsigned_abs());
    if ms >= 0 {
        UNIX_EPOCH + offset
    } else {
        UNIX_EPOCH - offset
    }
}

pub fn duration_ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

pub fn unix_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_millis()).map_or(i64::MIN, |ms| -ms),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub disposition: String,
    pub source_target_id: Option<String>,
}

#[derive(Debug, Error)]
pub enum OriginError {
    #[error("state database has no origin receipt; writer cannot start")]
    Missing,
    #[error("statedb: read origin receipt")]
    Read(#[from] sqlitedb::Error),
}

fn extended_code(error: &rusqlite::Error) -> Option<(ErrorCode, i32)> {
    error
        .sqlite_error()
        .map(|failure| (failure.code, failure.extended_code.get()))
}

pub fn is_constraint(error: &rusqlite::Error) -> bool {
    matches!(
        extended_code(error),
        Some((ErrorCode::ConstraintViolation, _))
    )
}

pub fn is_unique(error: &rusqlite::Error) -> bool {
    matches!(
        extended_code(error),
        Some((
            _,
            ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY
        ))
    )
}

pub fn is_trigger_rejection(error: &rusqlite::Error, code: &str) -> bool {
    let rusqlite::Error::SqliteFailure(failure, Some(message)) = error else {
        return false;
    };
    failure.extended_code.get() == ffi::SQLITE_CONSTRAINT_TRIGGER
        && message
            .strip_prefix(code)
            .is_some_and(|rest| rest.starts_with(':'))
}
