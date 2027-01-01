use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error;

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
    pub(super) const fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }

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
}
