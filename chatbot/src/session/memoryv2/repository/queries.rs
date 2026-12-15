pub const READ_APPEND_WINDOW: &str = include_str!("queries/read_append_window.sql");
pub const INSERT_RECENT_ITEMS: &str = include_str!("queries/insert_recent_items.sql");
pub const INSERT_APPLIED_EXCHANGE: &str = include_str!("queries/insert_applied_exchange.sql");
pub const DELETE_APPLIED_EXCHANGE_ITEM: &str =
    include_str!("queries/delete_applied_exchange_item.sql");
pub const DELETE_APPLIED_EXCHANGE_PART: &str =
    include_str!("queries/delete_applied_exchange_part.sql");
pub const COMMIT_COMPACTION: &str = include_str!("queries/commit_compaction.sql");
pub const VERIFY_COMPACTION_PREFIX: &str = include_str!("queries/verify_compaction_prefix.sql");
pub const DELETE_COMPACTED_ITEMS: &str = include_str!("queries/delete_compacted_items.sql");
pub const DELETE_COMPACTED_PARTS: &str = include_str!("queries/delete_compacted_parts.sql");
pub const INSERT_SEGMENT: &str = include_str!("queries/insert_segment.sql");
pub const TRIM_SEGMENTS: &str = include_str!("queries/trim_segments.sql");
pub const LOAD_SESSION_CONTEXT: &str = include_str!("queries/load_session_context.sql");
pub const READ_META: &str = include_str!("queries/read_meta.sql");
pub const DELETE_EXPIRED_PARTS: &str = include_str!("queries/delete_expired_parts.sql");
pub const SAVE_PART: &str = include_str!("queries/save_part.sql");
pub const PRUNE_CONTEXT_PARTS: &str = include_str!("queries/prune_context_parts.sql");
pub const REFRESH_EXPIRY: &str = include_str!("queries/refresh_expiry.sql");
pub const CATALOG_TOUCH_OWNER: &str = include_str!("queries/catalog_touch_owner.sql");
pub const CATALOG_DROP_EXPIRED: &str = include_str!("queries/catalog_drop_expired.sql");
pub const CATALOG_UPSERT_INDEX: &str = include_str!("queries/catalog_upsert_index.sql");
pub const CATALOG_TRIM_INDEX: &str = include_str!("queries/catalog_trim_index.sql");
pub const CATALOG_ACTIVATE: &str = include_str!("queries/catalog_activate.sql");
pub const CATALOG_EXTEND_ACTIVE: &str = include_str!("queries/catalog_extend_active.sql");

pub(super) const READ_BUDGET_METADATA: &str = include_str!("queries/read_budget_metadata.sql");
