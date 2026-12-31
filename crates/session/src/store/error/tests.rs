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
