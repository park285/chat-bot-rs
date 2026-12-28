use std::fmt;

use chatbot_session::SessionError;
use sqlitedb::{WriteError, rusqlite};

use super::reply::ReplyState;
use chatbot_features::artifact;

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    SessionDeletionInProgress,
    SessionDeleted,
    ClaimLost,
    Transition {
        action: &'static str,
        state: Option<ReplyState>,
    },
    ReservationMissing,
    TombstoneMissing,
    Corrupt(&'static str),
    Artifact(artifact::Error),
    Binding(SessionError),
    Publication(Box<dyn std::error::Error + Send + Sync>),
    Sql(&'static str, rusqlite::Error),
    Store(sqlitedb::Error),
    Expired,
    CommitUnknown(rusqlite::Error),
}

impl Error {
    pub(super) fn sql(context: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(context, source)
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

impl From<sqlitedb::Error> for Error {
    fn from(source: sqlitedb::Error) -> Self {
        Self::Store(source)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => write!(formatter, "invalid question reply: {reason}"),
            Self::SessionDeletionInProgress => {
                formatter.write_str("managed session deletion is in progress")
            }
            Self::ClaimLost => formatter.write_str("inbox claim lost before staging"),
            Self::SessionDeleted => formatter.write_str("managed session has been deleted"),
            Self::Transition {
                action,
                state: None,
            } => {
                write!(
                    formatter,
                    "{action} question reply: staged reply is missing"
                )
            }
            Self::Transition {
                action,
                state: Some(state),
            } => write!(
                formatter,
                "{action} question reply: reply is {}",
                state.into_str()
            ),
            Self::ReservationMissing => {
                formatter.write_str("finalize staged AI usage: reservation is missing")
            }
            Self::TombstoneMissing => formatter.write_str("session deletion tombstone is missing"),
            Self::Corrupt(reason) => {
                write!(formatter, "stored question reply is corrupt: {reason}")
            }
            Self::Artifact(_) => formatter.write_str("restore staged question artifact"),
            Self::Binding(_) => formatter.write_str("bind staged question reply thread"),
            Self::Publication(_) => formatter.write_str("publish answer session"),
            Self::Sql(context, _) => write!(formatter, "{context}"),
            Self::Store(_) => formatter.write_str("usage store"),
            Self::Expired => formatter.write_str("usage write deadline expired"),
            Self::CommitUnknown(_) => formatter.write_str("usage commit outcome unknown"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Artifact(source) => Some(source),
            Self::Binding(source) => Some(source),
            Self::Publication(source) => Some(source.as_ref()),
            Self::Sql(_, source) | Self::CommitUnknown(source) => Some(source),
            Self::Store(source) => Some(source),
            _ => None,
        }
    }
}
