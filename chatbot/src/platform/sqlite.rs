use std::ops::Deref;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlitedb::rusqlite::{self, ErrorCode, Params, Row, Transaction, ffi};
use sqlitedb::{Db, Migration, Owner, Role, WriteError, WriteOptions};
use tokio_util::task::task_tracker::{TaskTracker, TaskTrackerToken};

const WRITER_STATEMENT_CACHE_CAPACITY: usize = 256;

pub struct StateDb<R: Role = Owner> {
    db: Db<R>,
    operations: TaskTracker,
}

impl StateDb<Owner> {
    pub(crate) async fn upgrade(
        self,
        migrations: &[Migration],
        prepare: impl AsyncFnOnce(&Self) -> Result<(), sqlitedb::Error>,
        restore: impl AsyncFnOnce(&Self) -> Result<(), sqlitedb::Error>,
    ) -> Result<Self, sqlitedb::Error> {
        let migrated = async {
            prepare(&self).await?;
            self.db.migrate(migrations).await?;
            restore(&self).await
        }
        .await;
        if let Err(error) = migrated {
            return Err(match self.close().await {
                Ok(()) => error,
                Err(closing) => sqlitedb::Error::Joined(vec![error, closing]),
            });
        }
        Ok(self)
    }
}

impl<R: Role> StateDb<R> {
    pub(crate) fn tracking(db: Db<R>) -> Self {
        Self {
            db,
            operations: TaskTracker::new(),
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

    pub(crate) fn operation(&self) -> Result<TaskTrackerToken, sqlitedb::Error> {
        let token = self.operations.token();
        if self.operations.is_closed() {
            return Err(sqlitedb::Error::Closed);
        }
        Ok(token)
    }

    pub async fn read<T, E, F>(&self, read: F) -> Result<T, E>
    where
        F: FnOnce(&rusqlite::Connection) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: From<sqlitedb::Error> + Send + 'static,
    {
        let running = self.operation()?;
        self.db
            .read(move |connection| {
                let result = read(connection);
                drop(running);
                result
            })
            .await
    }

    pub async fn close(&self) -> Result<(), sqlitedb::Error> {
        self.operations.close();
        self.operations.wait().await;
        self.db.close().await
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
