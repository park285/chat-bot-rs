pub const BIND_THREAD_STATE: &str = include_str!("queries/bind_thread_state.sql");
pub const OCCUPIES_SESSION_SLOT: &str = include_str!("queries/occupies_session_slot.sql");
pub const COUNT_OWNED_SESSIONS: &str = include_str!("queries/count_owned_sessions.sql");
pub const COUNT_PINNED: &str = include_str!("queries/count_pinned.sql");
pub const DELETE_EXPIRED_CONTEXT: &str = include_str!("queries/delete_expired_context.sql");
pub const DELETE_IMPLICIT_THREAD_BINDING: &str =
    include_str!("queries/delete_implicit_thread_binding.sql");
pub const DELETE_METADATA: &str = include_str!("queries/delete_metadata.sql");
pub const DELETE_SESSION_ACTIVE: &str = include_str!("queries/delete_session_active.sql");
pub const DELETE_SESSION_INDEX: &str = include_str!("queries/delete_session_index.sql");
pub const DELETE_SESSION_OWNER: &str = include_str!("queries/delete_session_owner.sql");
pub const DELETE_SESSION_PARTS: &str = include_str!("queries/delete_session_parts.sql");
pub const EVICT_THREAD_BINDINGS: &str = include_str!("queries/evict_thread_bindings.sql");
pub const EXPIRE_PINS: &str = include_str!("queries/expire_pins.sql");
pub const GET_ACTIVE_SESSION: &str = include_str!("queries/get_active_session.sql");
pub const GET_METADATA_BY_SEQ: &str = include_str!("queries/get_metadata_by_seq.sql");
pub const GET_METADATA_BY_SESSION_IDS: &str =
    include_str!("queries/get_metadata_by_session_ids.sql");
pub const INCREMENT_TURN_COUNT: &str = include_str!("queries/increment_turn_count.sql");
pub const INSERT_THREAD_BINDING: &str = include_str!("queries/insert_thread_binding.sql");
pub const INSERT_TURN_APPLICATION: &str = include_str!("queries/insert_turn_application.sql");
pub const LIST_EVICTABLE_OWNER_SESSIONS: &str =
    include_str!("queries/list_evictable_owner_sessions.sql");
pub const LIST_OVERFLOW_SESSIONS: &str = include_str!("queries/list_overflow_sessions.sql");
pub const LIST_SESSIONS: &str = include_str!("queries/list_sessions.sql");
pub const LIST_STALE_UNINDEXED_SESSIONS: &str =
    include_str!("queries/list_stale_unindexed_sessions.sql");
pub const NEXT_SEQ: &str = include_str!("queries/next_seq.sql");
pub const PROMOTE_THREAD_BINDING: &str = include_str!("queries/promote_thread_binding.sql");
pub const PRUNE_CATALOG_ACTIVE: &str = include_str!("queries/prune_catalog_active.sql");
pub const PRUNE_CATALOG_INDEX: &str = include_str!("queries/prune_catalog_index.sql");
pub const PRUNE_TURN_APPLICATIONS_BEFORE: &str =
    include_str!("queries/prune_turn_applications_before.sql");
pub const REFRESH_PINNED_CONTEXT_EXPIRY: &str =
    include_str!("queries/refresh_pinned_context_expiry.sql");
pub const RESET_TURN_COUNT: &str = include_str!("queries/reset_turn_count.sql");
pub const RESOLVE_THREAD: &str = include_str!("queries/resolve_thread.sql");
pub const SET_PINNED: &str = include_str!("queries/set_pinned.sql");
pub const TURN_TARGET_EXISTS: &str = include_str!("queries/turn_target_exists.sql");
pub const UPSERT_METADATA: &str = include_str!("queries/upsert_metadata.sql");
