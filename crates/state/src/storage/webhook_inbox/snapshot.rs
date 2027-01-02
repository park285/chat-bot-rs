use std::time::{Duration, SystemTime};

use sqlitedb::rusqlite::params;

use super::queries::{
    INBOX_READY_SNAPSHOT, READ_ACTIVE_BACKLOG_SNAPSHOT, READ_TERMINAL_BACKLOG_SNAPSHOT,
};
use super::store::row_count;
use super::{admission::SCOPE, error::Error, repository::Repository};
use crate::storage::statedb::unix_ms;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadySnapshot {
    pub depth: usize,
    pub oldest_age: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActiveBacklog {
    pub oldest_retry_age: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalBacklog {
    pub dead: usize,
    pub unresolved_dead: usize,
    pub oldest_dead_age: Duration,
}

impl Repository {
    pub async fn ready_snapshot(&self) -> Result<ReadySnapshot, Error> {
        self.db
            .read(|connection| {
                let now = unix_ms(SystemTime::now());
                let (depth, oldest) = connection
                    .query_row(INBOX_READY_SNAPSHOT, params![SCOPE, now], |row| {
                        Ok((row_count(row.get(0)?), row.get::<_, Option<i64>>(1)?))
                    })
                    .map_err(Error::sql("inbox ready snapshot"))?;
                let oldest_age = oldest
                    .filter(|oldest| *oldest < now)
                    .map_or(Duration::ZERO, |oldest| {
                        Duration::from_millis(now.abs_diff(oldest))
                    });
                Ok(ReadySnapshot { depth, oldest_age })
            })
            .await
    }

    pub async fn active_backlog(&self) -> Result<ActiveBacklog, Error> {
        self.db
            .read(|connection| {
                connection
                    .query_row(
                        READ_ACTIVE_BACKLOG_SNAPSHOT,
                        [unix_ms(SystemTime::now())],
                        |row| {
                            Ok(ActiveBacklog {
                                oldest_retry_age: backlog_age(row.get(0)?),
                            })
                        },
                    )
                    .map_err(Error::sql("read active backlog snapshot"))
            })
            .await
    }

    pub async fn terminal_backlog(&self) -> Result<TerminalBacklog, Error> {
        self.db
            .read(|connection| {
                connection
                    .query_row(
                        READ_TERMINAL_BACKLOG_SNAPSHOT,
                        [unix_ms(SystemTime::now())],
                        |row| {
                            Ok(TerminalBacklog {
                                dead: row_count(row.get(0)?),
                                oldest_dead_age: backlog_age(row.get(1)?),
                                unresolved_dead: row_count(row.get(2)?),
                            })
                        },
                    )
                    .map_err(Error::sql("read terminal backlog snapshot"))
            })
            .await
    }
}

fn backlog_age(seconds: f64) -> Duration {
    if seconds > 0.0 {
        Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)
    } else {
        Duration::ZERO
    }
}
