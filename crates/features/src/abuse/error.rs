use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("abuse tracker backend unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("abuse tracker backend unavailable: {0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("state commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
    #[error("mute duration below storage precision")]
    MuteBelowPrecision,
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
