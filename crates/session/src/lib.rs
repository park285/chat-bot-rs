mod catalog;
mod error;
mod id;
pub mod memoryv2;
pub mod messages;
mod metadata;
pub mod planning;
pub mod prompt;
mod queries;
mod store;
mod thread_binding;
mod turn_messages;

#[cfg(test)]
mod tests;

use sqlitedb::WriteOptions;
use tokio::time::Instant;

use chatbot_state::storage::statedb::{StateDb, Tx};

pub use catalog::{
    Activation, ActiveSelection, PruneRule, PruneScan, PruneSet, active_selection,
    occupies_session_slot, prunable_sessions,
};
pub use catalog::{
    Catalog, PrunableSession, SessionRef, count_owned_sessions, delete_owned_session,
    evictable_owner_sessions, prune_expired,
};
pub use error::SessionError;
pub use id::{SessionId, SessionIdError};
pub use metadata::{
    MetadataRepo, SessionMetadata, TurnApplication, TurnCountApplyResult, allocate_seq,
    insert_metadata, prune_turn_applications_before, reset_session_memory,
};
pub use metadata::{metadata_by_ids, turn_applied};
pub use planning::SessionPlan;
pub use store::{
    COMPACTION_JOB_KIND, CloseError, CompactError, CompactionSettings, ConfigError, Exchange,
    MemoryOptions, PreGeneration, Store, StoreError,
};
pub use thread_binding::resolve_thread;
pub use thread_binding::{
    THREAD_BINDINGS_PER_OWNER, ThreadBinding, ThreadResolution, ThreadResolutionSource,
    bind_reply_thread,
};
pub use turn_messages::{
    Session, SessionRevision, Turn, context_messages, context_messages_for_persona,
    normalize_turn_messages, recent_context_messages,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionOwner<'a> {
    pub room_id: &'a str,
    pub user_id: &'a str,
}

impl<'a> SessionOwner<'a> {
    pub const fn new(room_id: &'a str, user_id: &'a str) -> Self {
        Self { room_id, user_id }
    }

    fn trimmed(self) -> [String; 2] {
        [self.room_id, self.user_id].map(|part| part.trim().to_owned())
    }

    pub(crate) fn owned(self) -> [String; 2] {
        [self.room_id, self.user_id].map(str::to_owned)
    }
}

async fn write<T, F>(db: &StateDb, deadline: Option<Instant>, apply: F) -> Result<T, SessionError>
where
    F: FnOnce(&Tx<'_>) -> Result<T, SessionError> + Send + 'static,
    T: Send + 'static,
{
    let options = WriteOptions {
        deadline,
        ..WriteOptions::default()
    };
    db.write(options, apply)
        .await
        .map_err(SessionError::from_write)
}
