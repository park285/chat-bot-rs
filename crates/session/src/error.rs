use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error;

use super::memoryv2::ContextError;

const THREAD_BINDING_CONFLICT_SQL_STATE: &str = "PTB01";
const THREAD_BINDING_OWNER_SQL_STATE: &str = "PTB02";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SessionError {
    #[error("session metadata not found")]
    MetadataNotFound,
    #[error("session metadata identity is required")]
    IdentityRequired,
    #[error("session thread binding requires room, user, thread, and session IDs")]
    ThreadBindingIncomplete,
    #[error("session thread binding conflicts with an existing owner")]
    ThreadBindingConflict,
    #[error("session thread binding owner is unavailable")]
    ThreadBindingOwnerUnavailable,
    #[error("unknown thread resolution source")]
    UnknownResolutionSource,
    #[error("invalid session id: not a ULID")]
    InvalidSessionId,
    #[error("session owner missing or deletion in progress")]
    PublicationBlocked,
    #[error("session deletion requires confirmed owner and tombstone")]
    DeletionUnconfirmed,
    #[error("session has unfinished replies")]
    RepliesPending,
    #[error("session catalog unavailable")]
    CatalogUnavailable,
    #[error(transparent)]
    Storage(#[from] ContextError),
}

impl SessionError {
    pub fn sql(source: &rusqlite::Error) -> Self {
        Self::Storage(ContextError::sql(source))
    }

    pub fn binding_sql(source: &rusqlite::Error) -> Self {
        if chatbot_state::storage::statedb::is_trigger_rejection(
            source,
            THREAD_BINDING_CONFLICT_SQL_STATE,
        ) {
            Self::ThreadBindingConflict
        } else {
            Self::sql(source)
        }
    }

    pub fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => Self::from(source),
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Storage(ContextError::Expired),
            WriteError::CommitUnknown(source) => {
                Self::Storage(ContextError::from_write(WriteError::CommitUnknown(source)))
            }
        }
    }

    pub const fn is_thread_binding_permanent(self) -> bool {
        matches!(
            self,
            Self::ThreadBindingConflict | Self::ThreadBindingOwnerUnavailable
        )
    }

    pub const fn thread_binding_sql_state(self) -> Option<&'static str> {
        match self {
            Self::ThreadBindingConflict => Some(THREAD_BINDING_CONFLICT_SQL_STATE),
            Self::ThreadBindingOwnerUnavailable => Some(THREAD_BINDING_OWNER_SQL_STATE),
            _ => None,
        }
    }

    pub(super) const fn published(self) -> Self {
        match self {
            Self::ThreadBindingConflict
            | Self::ThreadBindingOwnerUnavailable
            | Self::PublicationBlocked
            | Self::Storage(ContextError::CommitUnknown { .. } | ContextError::Expired) => self,
            _ => Self::CatalogUnavailable,
        }
    }
}

impl From<sqlitedb::Error> for SessionError {
    fn from(source: sqlitedb::Error) -> Self {
        Self::Storage(ContextError::from(source))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use chatbot_platform::errorchain::Chain;

    use super::SessionError;
    use crate::memoryv2::ContextError;

    #[test]
    fn storage_error_delegates_display_and_source_without_duplicating_chain() {
        let error = SessionError::Storage(ContextError::Expired);
        assert!(error.source().is_none());
        assert_eq!(Chain(&error).to_string(), ContextError::Expired.to_string());
    }
}
