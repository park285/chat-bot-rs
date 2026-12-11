use std::error::Error as StdError;
use std::fmt;

use sqlitedb::WriteError;
use sqlitedb::rusqlite;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextError {
    Owner,
    Unsupported,
    RecentTooShort,
    PrefixFirstMismatch,
    PrefixLastMismatch,
    VersionMismatch,
    CatalogExpiry,
    Storage { code: Option<i32> },
    Expired,
    CommitUnknown { code: Option<i32> },
}

impl ContextError {
    pub fn sql(source: &rusqlite::Error) -> Self {
        Self::Storage {
            code: extended_code(source),
        }
    }

    pub fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => Self::from(source),
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Expired,
            WriteError::CommitUnknown(source) => Self::CommitUnknown {
                code: extended_code(&source),
            },
        }
    }
}

fn extended_code(source: &rusqlite::Error) -> Option<i32> {
    source
        .sqlite_error()
        .map(|failure| failure.extended_code.get())
}

impl From<sqlitedb::Error> for ContextError {
    fn from(source: sqlitedb::Error) -> Self {
        match &source {
            sqlitedb::Error::Deadline => Self::Expired,
            sqlitedb::Error::Sqlite { source, .. } => Self::Storage {
                code: extended_code(source),
            },
            _ => Self::Storage { code: None },
        }
    }
}

impl fmt::Display for ContextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Owner => "session context owner unavailable",
            Self::Unsupported => "unsupported session memory snapshot",
            Self::RecentTooShort => "recent_too_short",
            Self::PrefixFirstMismatch => "prefix_first_mismatch",
            Self::PrefixLastMismatch => "prefix_last_mismatch",
            Self::VersionMismatch => "session compaction version mismatch",
            Self::CatalogExpiry => "invalid session catalog expiry",
            Self::Storage { code: Some(code) } => {
                return write!(formatter, "session context storage failure (sqlite {code})");
            }
            Self::Storage { code: None } => "session context storage failure",
            Self::Expired => "session context write deadline passed",
            Self::CommitUnknown { code: Some(code) } => {
                return write!(
                    formatter,
                    "session context commit outcome unknown (sqlite {code})"
                );
            }
            Self::CommitUnknown { code: None } => "session context commit outcome unknown",
        };
        formatter.write_str(text)
    }
}

impl StdError for ContextError {}
