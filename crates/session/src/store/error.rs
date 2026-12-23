use std::sync::Arc;

use thiserror::Error;

use super::super::memoryv2::{ContextError, PatchDecodeError, PatchError, PatchGenerationError};

#[derive(Clone, Debug, Error)]
pub enum CompactError {
    #[error(transparent)]
    Storage(ContextError),
    #[error("prompt guard unavailable")]
    GuardUnavailable,
    #[error("build memoryv2 patch request failed")]
    Request,
    #[error("generate memoryv2 patch failed")]
    Generation,
    #[error("generate memoryv2 patch failed")]
    Provider(#[source] Arc<PatchGenerationError>),
    #[error("memoryv2 patch output repeated protected instructions")]
    Restricted,
    #[error("decode memoryv2 patch output failed")]
    Decode(#[source] PatchDecodeError),
    #[error("validate memoryv2 patch")]
    Invalid(#[source] PatchError),
    #[error("memoryv2 patch fully omitted by prompt guard")]
    FullyOmitted,
    #[error("memoryv2 compaction deadline passed")]
    Timeout,
    #[error("memoryv2 compaction canceled by shutdown")]
    Canceled,
    #[error("memoryv2 compaction stage panicked")]
    Panicked,
}

#[derive(Clone, Debug, Error)]
pub enum StoreError {
    #[error("session id is required")]
    SessionIdRequired,
    #[error("session store closed")]
    Closed,
    #[error("counted-input budget is required but unavailable")]
    BudgetUnavailable,
    #[error("native video model has no configured context window")]
    NoContextWindow,
    #[error("pre-generation input budget exceeded: input_tokens={input_tokens} limit={limit}")]
    InputBudgetExceeded { input_tokens: i64, limit: i64 },
    #[error("start compact before generation: wait for in-flight compaction timed out")]
    StartTimeout,
    #[error(transparent)]
    Storage(ContextError),
    #[error("run memoryv2 pre-generation compaction")]
    Compact(#[source] CompactError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("close memoryv2 compaction pool: {pending} tasks still running")]
pub struct CloseError {
    pub pending: usize,
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use chatbot_platform::errorchain::Chain;

    use super::{CompactError, StoreError};
    use crate::memoryv2::ContextError;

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
