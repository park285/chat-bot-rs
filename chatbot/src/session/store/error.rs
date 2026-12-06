use std::fmt;

use super::super::memoryv2::{ContextError, PatchError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactError {
    Storage(ContextError),
    GuardUnavailable,
    Request,
    Generation,
    Restricted,
    Decode,
    Invalid(PatchError),
    FullyOmitted,
    Timeout,
    Canceled,
    Panicked,
}

impl fmt::Display for CompactError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Storage(source) => return source.fmt(formatter),
            Self::Invalid(_) => "validate memoryv2 patch",
            Self::GuardUnavailable => "prompt guard unavailable",
            Self::Request => "build memoryv2 patch request failed",
            Self::Generation => "generate memoryv2 patch failed",
            Self::Restricted => "memoryv2 patch output repeated protected instructions",
            Self::Decode => "decode memoryv2 patch output failed",
            Self::FullyOmitted => "memoryv2 patch fully omitted by prompt guard",
            Self::Timeout => "memoryv2 compaction deadline passed",
            Self::Canceled => "memoryv2 compaction canceled by shutdown",
            Self::Panicked => "memoryv2 compaction stage panicked",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for CompactError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(source) => source.source(),
            Self::Invalid(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    SessionIdRequired,
    IdempotencyKeyRequired,
    Closed,
    BudgetUnavailable,
    NoContextWindow,
    InputBudgetExceeded { input_tokens: i64, limit: i64 },
    StartTimeout,
    Storage(ContextError),
    Compact(CompactError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::SessionIdRequired => "session id is required",
            Self::IdempotencyKeyRequired => "session idempotency key is required",
            Self::Closed => "session store closed",
            Self::BudgetUnavailable => "counted-input budget is required but unavailable",
            Self::NoContextWindow => "native video model has no configured context window",
            Self::StartTimeout => {
                "start compact before generation: wait for in-flight compaction timed out"
            }
            Self::InputBudgetExceeded {
                input_tokens,
                limit,
            } => {
                return write!(
                    formatter,
                    "pre-generation input budget exceeded: input_tokens={input_tokens} limit={limit}"
                );
            }
            Self::Storage(source) => return source.fmt(formatter),
            Self::Compact(_) => "run memoryv2 pre-generation compaction",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(source) => source.source(),
            Self::Compact(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseError {
    pub pending: usize,
}

impl fmt::Display for CloseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "close memoryv2 compaction pool: {} tasks still running",
            self.pending
        )
    }
}

impl std::error::Error for CloseError {}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use super::{CompactError, StoreError};
    use crate::platform::errorchain::Chain;
    use crate::session::memoryv2::ContextError;

    #[test]
    fn store_and_compact_storage_errors_do_not_duplicate_chain_output() {
        let compact = CompactError::Storage(ContextError::Expired);
        let store = StoreError::Storage(ContextError::Expired);
        assert!(compact.source().is_none());
        assert!(store.source().is_none());
        assert_eq!(
            Chain(&compact).to_string(),
            ContextError::Expired.to_string()
        );
        assert_eq!(Chain(&store).to_string(), ContextError::Expired.to_string());
    }
}
