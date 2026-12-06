use std::error::Error as StdError;
use std::fmt;

use sqlitedb::WriteError;
use sqlitedb::rusqlite;

use super::memoryv2::ContextError;

const THREAD_BINDING_CONFLICT_SQL_STATE: &str = "PTB01";
const THREAD_BINDING_OWNER_SQL_STATE: &str = "PTB02";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    MetadataNotFound,
    IdentityRequired,
    ThreadBindingIncomplete,
    ThreadBindingConflict,
    ThreadBindingOwnerUnavailable,
    UnknownResolutionSource,
    InvalidSessionId,
    PublicationBlocked,
    DeletionUnconfirmed,
    CatalogUnavailable,
    Storage(ContextError),
}

impl SessionError {
    pub fn sql(source: &rusqlite::Error) -> Self {
        Self::Storage(ContextError::sql(source))
    }

    pub fn binding_sql(source: &rusqlite::Error) -> Self {
        if crate::storage::statedb::is_trigger_rejection(source, THREAD_BINDING_CONFLICT_SQL_STATE)
        {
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

impl From<ContextError> for SessionError {
    fn from(source: ContextError) -> Self {
        Self::Storage(source)
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MetadataNotFound => "session metadata not found",
            Self::IdentityRequired => "session metadata identity is required",
            Self::ThreadBindingIncomplete => {
                "session thread binding requires room, user, thread, and session IDs"
            }
            Self::ThreadBindingConflict => {
                "session thread binding conflicts with an existing owner"
            }
            Self::ThreadBindingOwnerUnavailable => "session thread binding owner is unavailable",
            Self::UnknownResolutionSource => "unknown thread resolution source",
            Self::InvalidSessionId => "invalid session id: not a ULID",
            Self::PublicationBlocked => "session owner missing or deletion in progress",
            Self::DeletionUnconfirmed => "session deletion requires confirmed owner and tombstone",
            Self::CatalogUnavailable => "session catalog unavailable",
            Self::Storage(source) => return source.fmt(formatter),
        })
    }
}

impl StdError for SessionError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Storage(source) => source.source(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use super::SessionError;
    use crate::platform::errorchain::Chain;
    use crate::session::memoryv2::ContextError;

    #[test]
    fn storage_error_delegates_display_and_source_without_duplicating_chain() {
        let error = SessionError::Storage(ContextError::Expired);
        assert!(error.source().is_none());
        assert_eq!(Chain(&error).to_string(), ContextError::Expired.to_string());
    }
}
