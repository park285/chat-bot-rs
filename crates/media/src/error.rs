use std::error::Error as StdError;
use std::fmt;

pub type FetchError = Box<dyn StdError + Send + Sync>;

#[derive(Debug)]
pub enum MediaError {
    InvalidChunkResponse,
    TooLarge,
    Integrity,
    Format,
    Metadata,
    Incomplete,
    Expired,
    Canceled,
    Fetch(FetchError),
}

impl fmt::Display for MediaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChunkResponse => formatter.write_str("invalid media chunk response"),
            Self::TooLarge => formatter.write_str("media exceeds the size limit"),
            Self::Integrity => formatter.write_str("media integrity validation failed"),
            Self::Format => formatter.write_str("unsupported media format"),
            Self::Metadata => formatter.write_str("media chunk metadata is not stable"),
            Self::Incomplete => formatter.write_str("media chunks are incomplete"),
            Self::Expired => formatter.write_str("media assembly deadline exceeded"),
            Self::Canceled => formatter.write_str("media offload work canceled"),
            Self::Fetch(_) => formatter.write_str("fetch Iris media chunk"),
        }
    }
}

impl StdError for MediaError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Fetch(source) => Some(source.as_ref()),
            _ => None,
        }
    }
}
