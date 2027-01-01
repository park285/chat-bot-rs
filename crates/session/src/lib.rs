mod catalog;
mod error;
mod id;
pub mod memoryv2;
pub mod messages;
mod metadata;
mod owner;
pub mod planning;
pub mod prompt;
mod queries;
mod store;
mod thread_binding;
mod turn_messages;
mod writes;

#[cfg(test)]
mod tests;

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
    MetadataRepo, SessionMetadata, allocate_seq, insert_metadata, prune_turn_applications_before,
    reset_session_memory,
};
pub use metadata::{metadata_by_ids, turn_applied};
pub use owner::SessionOwner;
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
