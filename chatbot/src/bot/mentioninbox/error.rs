use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;

use super::MAX_MARKDOWN_CHARS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
pub enum Invalid {
    #[error("mention inbox retention must be > 0")]
    ZeroRetention,
    #[error("mention inbox prune interval must be > 0")]
    ZeroInterval,
    #[error("mention inbox prune batch size must be > 0")]
    ZeroBatchSize,
    #[error("mention digest markdown body is empty")]
    EmptyBody,
    #[error(
        "mention digest markdown body exceeds {} Unicode code points",
        MAX_MARKDOWN_CHARS
    )]
    BodyTooLong,
    #[error("mention digest markdown body hash mismatch")]
    BodyHashMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, DeriveError)]
pub enum Permanent {
    #[error("stored mention digest body integrity check failed")]
    StoredBodyIntegrity,
    #[error("mention digest claim has no claimed items")]
    NoClaimedItems,
    #[error("mention digest claim item state changed during transition")]
    ClaimedItemChanged,
    #[error("complete mention digest claim items: updated {updated} of {expected} rows")]
    CompletionCount { updated: usize, expected: usize },
    #[error("mention digest claim state changed during completion")]
    ClaimStateChanged,
}

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("{0}")]
    Invalid(Invalid),
    #[error("mention digest claim not found")]
    ClaimNotFound,
    #[error("mention digest claim is not ready")]
    ClaimNotReady,
    #[error("mention digest permanent validation failure: {0}")]
    Permanent(Permanent),
    #[error("{action}: updated {updated} of {expected} rows")]
    RowCount {
        action: &'static str,
        updated: usize,
        expected: usize,
    },
    #[error("mention inbox state unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("{0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("mention inbox commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
}

impl Error {
    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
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

    pub const fn is_permanent(&self) -> bool {
        matches!(self, Self::Permanent(_))
    }
}
