use std::fmt;

use chatbot_platform::errorchain::Chain;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    PackNotFound(String),
    NotFound,
    MissingBlob,
    InvalidManifest(String),
    Io(String),
    Storage(String),
    Interrupted,
}

impl Error {
    pub(super) fn io(context: &str, error: &std::io::Error) -> Self {
        Self::Io(format!("{context}: {error}", error = Chain(error)))
    }
}

impl From<sqlitedb::Error> for Error {
    fn from(error: sqlitedb::Error) -> Self {
        Self::Storage(format!("statedb: {error}", error = Chain(&error)))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackNotFound(pack) => write!(formatter, "emoticon pack not found: {pack}"),
            Self::NotFound => formatter.write_str("emoticon entry not found"),
            Self::MissingBlob => formatter.write_str("emoticon blob missing"),
            Self::InvalidManifest(detail) => {
                write!(formatter, "emoticon manifest is invalid: {detail}")
            }
            Self::Io(detail) | Self::Storage(detail) => formatter.write_str(detail),
            Self::Interrupted => formatter.write_str("emoticon warmup interrupted"),
        }
    }
}

impl std::error::Error for Error {}
