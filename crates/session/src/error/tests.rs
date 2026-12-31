use std::error::Error as StdError;

use chatbot_platform::errorchain::Chain;

use super::SessionError;
use crate::memoryv2::ContextError;

#[test]
fn storage_error_delegates_display_and_source_without_duplicating_chain() {
    let error = SessionError::Storage(ContextError::Expired);
    assert!(error.source().is_none());
    assert_eq!(Chain(&error).to_string(), ContextError::Expired.to_string());
}
