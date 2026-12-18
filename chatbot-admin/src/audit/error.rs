use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;

use super::InvalidCursor;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("normalize audit list: decode audit cursor")]
    InvalidCursor(#[source] InvalidCursor),
    #[error("admin audit log unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("admin audit log unavailable")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("state commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
    #[error("invalid stored admin audit entry")]
    InvalidStoredEntry(#[source] serde_json::Error),
    #[error("encode admin audit entry")]
    Encode(#[source] serde_json::Error),
    #[error("invalid admin audit creation time")]
    ClockOutOfRange,
}

impl Error {
    pub(super) fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => {
                Self::Unavailable(source)
            }
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Unavailable(sqlitedb::Error::Deadline),
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }

    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }
}
