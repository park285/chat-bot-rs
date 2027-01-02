use thiserror::Error as DeriveError;

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("parse question help catalog")]
    Parse(#[source] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}
