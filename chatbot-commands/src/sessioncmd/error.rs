use chatbot_features::types::LockScope;
use chatbot_features::usage;
use chatbot_state::session::{SessionError, SessionIdError};
use sqlitedb::{WriteError, rusqlite};
use thiserror::Error as DeriveError;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("session reset audit")]
    Audit(#[from] chatbot_admin::audit::Error),
    #[error("managed session")]
    Session(#[from] SessionError),
    #[error("check draw ownership")]
    Draw(#[from] chatbot_features::quota::Error),
    #[error("session reply guard")]
    Replies(#[from] usage::Error),
    #[error("create session id")]
    SessionId(#[source] SessionIdError),
    #[error("resolve active session: metadata scope mismatch")]
    ScopeMismatch,
    #[error("resolve active session: exact metadata thread mismatch")]
    ExactThreadMismatch,
    #[error("session max count reached: max={0}")]
    MaxCount(usize),
    #[error("resolve question session: inbound thread and root identity are unavailable")]
    MissingThreadIdentity,
    #[error("session target room is required")]
    TargetRoomRequired,
    #[error("session target user is required")]
    TargetUserRequired,
    #[error("session target busy: {0} lock")]
    TargetBusy(LockScope),
    #[error("encode session prune candidates")]
    Candidates(#[source] serde_json::Error),
    #[error("session write")]
    Database(#[from] sqlitedb::Error),
    #[error("session write deadline expired")]
    Expired,
    #[error("session commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
}

impl Error {
    pub(super) fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(sqlitedb::Error::Deadline) | WriteError::Expired => {
                Self::Expired
            }
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => {
                Self::Database(source)
            }
            WriteError::Aborted(source) => source,
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }
}
