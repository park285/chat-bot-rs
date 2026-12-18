use sqlitedb::{WriteError, rusqlite};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("verify draw handoff ownership")]
    Claim(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("draw state coordination key unavailable")]
    CoordinationKey,
    #[error("draw state limit exceeded: {kind} {actual} exceeds {limit}")]
    Limit {
        kind: &'static str,
        actual: usize,
        limit: usize,
    },
    #[error("invalid draw state: {0}")]
    Invalid(&'static str),
    #[error("no valid draw state candidate among {0} stored records")]
    NoValidCandidate(usize),
    #[error("{0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("draw state database unavailable")]
    Store(#[from] sqlitedb::Error),
    #[error("draw state write deadline expired")]
    Expired,
    #[error("draw state commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
    #[error("encode draw state record")]
    Encoding,
}

impl StateError {
    pub fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }

    pub fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(sqlitedb::Error::Deadline) | WriteError::Expired => {
                Self::Expired
            }
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => Self::Store(source),
            WriteError::Aborted(source) => source,
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }
}
