use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;

use super::cursor::InvalidCursor;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("normalize audit list: decode audit cursor")]
    InvalidCursor(#[source] InvalidCursor),
    #[error("admin audit log unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("admin audit log unavailable")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("invalid stored admin audit entry")]
    InvalidStoredEntry(#[source] serde_json::Error),
    #[error("encode admin audit entry")]
    Encode(#[source] serde_json::Error),
    #[error("invalid admin audit creation time")]
    ClockOutOfRange,
}

impl Error {
    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }
}
