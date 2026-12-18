use std::error::Error as StdError;
use std::fmt;

use super::media_ref::InvalidMediaRef;

pub type FetchError = Box<dyn StdError + Send + Sync>;

#[derive(Debug)]
pub enum MediaError {
    InvalidRef(InvalidMediaRef),
    InvalidChunkResponse,
    TooLarge,
    Integrity,
    Format,
    Metadata,
    Incomplete,
    BudgetMissing,
    BudgetMismatch,
    AlreadyConsumed,
    Expired,
    Canceled,
    Fetch(FetchError),
}

impl fmt::Display for MediaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRef(_) => formatter.write_str("parse media ref"),
            Self::InvalidChunkResponse => formatter.write_str("invalid media chunk response"),
            Self::TooLarge => formatter.write_str("media exceeds the size limit"),
            Self::Integrity => formatter.write_str("media integrity validation failed"),
            Self::Format => formatter.write_str("unsupported media format"),
            Self::Metadata => formatter.write_str("media chunk metadata is not stable"),
            Self::Incomplete => formatter.write_str("media chunks are incomplete"),
            Self::BudgetMissing => formatter.write_str("multi-image batch budget is missing"),
            Self::BudgetMismatch => {
                formatter.write_str("media ref does not belong to the batch budget")
            }
            Self::AlreadyConsumed => {
                formatter.write_str("media index was already consumed in this batch")
            }
            Self::Expired => formatter.write_str("media assembly deadline exceeded"),
            Self::Canceled => formatter.write_str("media offload work canceled"),
            Self::Fetch(_) => formatter.write_str("fetch Iris media chunk"),
        }
    }
}

impl StdError for MediaError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::InvalidRef(source) => Some(source),
            Self::Fetch(source) => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl From<InvalidMediaRef> for MediaError {
    fn from(source: InvalidMediaRef) -> Self {
        Self::InvalidRef(source)
    }
}
