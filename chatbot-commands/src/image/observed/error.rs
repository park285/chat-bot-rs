use chatbot_features::media::InvalidImageSource;
use sqlitedb::WriteError;
use sqlitedb::rusqlite;
use thiserror::Error;

use super::AnchorKeyUnavailable;

#[derive(Debug, Error)]
pub enum ObservedError {
    #[error("observed image anchor key unavailable")]
    AnchorKey,
    #[error("invalid image source")]
    InvalidSource,
    #[error("encode observed image record")]
    Encode,
    #[error("invalid observed image clock")]
    ClockOutOfRange,
    #[error("observed image backend unavailable")]
    Unavailable(#[from] sqlitedb::Error),
    #[error("observed image backend unavailable")]
    Sql(&'static str, #[source] rusqlite::Error),
    #[error("state commit outcome unknown")]
    CommitUnknown(#[source] rusqlite::Error),
}

impl ObservedError {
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

    pub(super) fn sql(action: &'static str) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Sql(action, source)
    }
}

impl From<AnchorKeyUnavailable> for ObservedError {
    fn from(_: AnchorKeyUnavailable) -> Self {
        Self::AnchorKey
    }
}

impl From<InvalidImageSource> for ObservedError {
    fn from(_: InvalidImageSource) -> Self {
        Self::InvalidSource
    }
}
