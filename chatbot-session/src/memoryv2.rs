mod brief;
mod budget;
mod codec;
mod compactor;
mod guard;
pub mod memtypes;
mod merge;
mod patch_generator;
mod prune;
mod rank;
mod repository;
mod validate;

#[cfg(test)]
mod tests;

pub use brief::render_brief;
pub use budget::{Budget, TriggerDecision, TriggerReason, estimate_tokens, projected_next_input};
pub use codec::{
    MAX_PATCH_JSON_DEPTH, MAX_PATCH_OUTPUT_BYTES, PatchDecodeError, SegmentRecord, decode,
    decode_patch, decode_turn, encode, encode_segment, encode_state,
};
pub use compactor::{CompactPrefix, PrefixTargets, choose_prefix_to_compact};
pub use guard::{
    ChatLogFilter, GuardSource, GuardUnavailable, GuardVerdict, MemoryGuard, OMITTED_CHAT_CONTENT,
    OMITTED_SEGMENT_SUMMARY, PatchFilter, filter_chat_log, filter_patch,
};
pub use merge::{build_existing_index, composite_key, merge_patch, normalize_key};
pub use patch_generator::{
    PATCH_DEVELOPER_PROMPT, PATCH_OPERATION, PATCH_RESPONSE_FORMAT, PATCH_SCHEMA_JSON,
    PATCH_SYSTEM_PROMPT, PATCH_USER_PROMPT, PatchGenerationError, PatchGenerator, PatchInput,
};
pub use prune::{DEFAULT_ACTIVE_CAP, DEFAULT_INACTIVE_CAP, PrunePolicy, prune_state};
pub use rank::{
    OWNER_ASSISTANT, OWNER_SHARED, OWNER_UNKNOWN, OWNER_USER, PRIORITY_HIGH, PRIORITY_NORMAL,
    STATUS_ACTIVE, STATUS_ARCHIVED, STATUS_RESOLVED, STATUS_SUPERSEDED,
};
pub use repository::{
    AppendParams, CATALOG_SESSIONS_PER_OWNER, CatalogTouch, CommitParams, CompactedBatch,
    ContextError, DEFAULT_RECENT_EMERGENCY_CEILING, Repository, SEGMENTS_MAX_LEN, prune_expired,
    touch_session_catalog,
};
pub use validate::{
    MAX_EVIDENCE_TURN_IDS, MAX_PATCH_ITEMS_PER_SECTION, MAX_PATCH_SUMMARY_BYTES,
    MAX_PATCH_TEXT_BYTES, PatchError, drop_oversized, validate_patch,
};
