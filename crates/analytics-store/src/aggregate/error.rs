use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AggregateError {
    #[error("analytics total exceeds int64")]
    Range,
    #[error("format analytics average")]
    Average,
}
