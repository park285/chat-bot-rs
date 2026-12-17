use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("image quota unavailable")]
    Unavailable,
    #[error("image quota exceeded: used {used} of {limit}")]
    Exceeded { used: i64, limit: i64 },
    #[error("draw operation claim lost")]
    ClaimLost,
    #[error("record draw preparation")]
    Grounding(#[source] chatbot_state::storage::webhook_inbox::Error),
    #[error("draw operation identity and lease are required")]
    MissingIdentity,
    #[error("draw operation owner mismatch")]
    OwnerMismatch,
    #[error("draw operation target changed")]
    TargetChanged,
    #[error("resolve draw thread before reservation")]
    Session(#[source] chatbot_state::session::SessionError),
    #[error("generate draw claim token")]
    Token,
    #[error("{0}")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("image quota state database")]
    Store(#[from] sqlitedb::Error),
    #[error("image quota write deadline exceeded")]
    Expired,
    #[error("image quota commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
}

impl Error {
    pub const fn is_exceeded(&self) -> bool {
        matches!(self, Self::Exceeded { .. })
    }

    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }

    pub(super) fn from_write(error: WriteError<Self>) -> Self {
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
