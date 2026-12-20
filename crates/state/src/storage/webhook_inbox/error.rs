use std::error::Error as StdError;
use std::fmt;

use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error as DeriveError;
use workercontract::AdmissionResult;

pub use iris_client::webhook::BoxError;

use chatbot_platform::errorchain::Chain;

#[derive(Debug)]
pub enum Error {
    Unavailable(sqlitedb::Error),
    Expired,
    CommitUnknown(rusqlite::Error),
    ClaimUnknown {
        source: rusqlite::Error,
        release: Option<Box<Self>>,
    },
    Sql(&'static str, rusqlite::Error),
    ClaimLost,
    MissingIdentity,
    MissingMetadata(&'static str),
    InvalidDecision(usize, &'static str),
    Invalid(&'static str),
    Recorder(BoxError),
    Reconcile(BoxError),
}

impl Error {
    pub const fn is_claim_lost(&self) -> bool {
        matches!(self, Self::ClaimLost)
    }

    pub const fn is_interrupted(&self) -> bool {
        matches!(
            self,
            Self::Expired | Self::Unavailable(sqlitedb::Error::Deadline)
        )
    }

    pub const fn is_closed(&self) -> bool {
        matches!(self, Self::Unavailable(sqlitedb::Error::Closed))
    }

    pub(super) fn from_write(error: WriteError<Self>) -> Self {
        match error {
            WriteError::NotStarted(source) | WriteError::RolledBack(source) => {
                Self::not_started(source)
            }
            WriteError::Aborted(source) => source,
            WriteError::Expired => Self::Expired,
            WriteError::CommitUnknown(source) => Self::CommitUnknown(source),
        }
    }

    pub(super) fn not_started(source: sqlitedb::Error) -> Self {
        match source {
            sqlitedb::Error::Deadline => Self::Expired,
            other => Self::Unavailable(other),
        }
    }

    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }
}

impl From<sqlitedb::Error> for Error {
    fn from(source: sqlitedb::Error) -> Self {
        Self::Unavailable(source)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(_) => formatter.write_str("webhook inbox state database unavailable"),
            Self::Expired => {
                formatter.write_str("webhook inbox write deadline expired before commit")
            }
            Self::CommitUnknown(_) => formatter.write_str("webhook inbox commit outcome unknown"),
            Self::ClaimUnknown { source, release } => {
                formatter.write_str("claim webhook inbox: commit outcome unknown")?;
                release.as_deref().map_or(Ok(()), |release| {
                    write!(
                        formatter,
                        ": {}; release unreturned webhook inbox claims: {}",
                        Chain(source),
                        Chain(release)
                    )
                })
            }
            Self::Sql(action, _) => write!(formatter, "webhook inbox {action}"),
            Self::ClaimLost => formatter.write_str("webhook inbox claim no longer owned"),
            Self::MissingIdentity => {
                formatter.write_str("webhook inbox message has no durable producer identity")
            }
            Self::MissingMetadata(stage) => {
                write!(formatter, "webhook inbox metadata missing for {stage}")
            }
            Self::InvalidDecision(index, problem) => {
                write!(
                    formatter,
                    "webhook inbox recovery decision {index} {problem}"
                )
            }
            Self::Invalid(problem) => formatter.write_str(problem),
            Self::Recorder(_) => formatter.write_str("record webhook inbox admission side effects"),
            Self::Reconcile(_) => formatter.write_str("reconcile inbox draw evidence"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Unavailable(source) => Some(source),
            Self::CommitUnknown(source)
            | Self::ClaimUnknown {
                source,
                release: None,
            }
            | Self::Sql(_, source) => Some(source),
            Self::Recorder(source) | Self::Reconcile(source) => Some(source.as_ref()),
            Self::ClaimUnknown {
                release: Some(_), ..
            }
            | Self::Expired
            | Self::ClaimLost
            | Self::MissingIdentity
            | Self::MissingMetadata(_)
            | Self::InvalidDecision(..)
            | Self::Invalid(_) => None,
        }
    }
}

#[derive(Debug, DeriveError)]
#[error("admit webhook inbox message")]
pub struct AdmitError {
    result: AdmissionResult,
    #[source]
    source: Error,
}

impl AdmitError {
    pub(super) const fn new(result: AdmissionResult, source: Error) -> Self {
        Self { result, source }
    }

    pub const fn result(&self) -> AdmissionResult {
        self.result
    }
}
