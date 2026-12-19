pub(super) const ADMIT_INBOX: &str = include_str!("queries/admit_inbox.sql");
pub(super) const APPLY_INBOX_RECOVERY: &str = include_str!("queries/apply_inbox_recovery.sql");
pub(super) const CLAIM_CANDIDATES: &str = include_str!("queries/claim_candidates.sql");
pub(super) const PARTITION_HEADS: &str = include_str!("queries/partition_heads.sql");
pub(super) const CLAIM_INBOX: &str = include_str!("queries/claim_inbox.sql");
pub(super) const COMPLETE_INBOX: &str = include_str!("queries/complete_inbox.sql");
pub(super) const DEFER_INBOX_UNTIL: &str = include_str!("queries/defer_inbox_until.sql");
pub(super) const INBOX_READY_SNAPSHOT: &str = include_str!("queries/inbox_ready_snapshot.sql");
pub(super) const INSERT_NONCE: &str = include_str!("queries/insert_nonce.sql");
pub(super) const MANUAL_REVIEW_INBOX: &str = include_str!("queries/manual_review_inbox.sql");
pub(super) const PRUNE_INBOX_COMPLETED: &str = include_str!("queries/prune_inbox_completed.sql");
pub(super) const PRUNE_INBOX_MANUAL_REVIEW: &str =
    include_str!("queries/prune_inbox_manual_review.sql");
pub(super) const PRUNE_NONCE: &str = include_str!("queries/prune_nonce.sql");
pub(super) const RELEASE_CLAIM_TOKEN: &str = include_str!("queries/release_claim_token.sql");
pub(super) const RELEASE_INBOX_AT: &str = include_str!("queries/release_inbox_at.sql");
pub(super) const BLOCK_DEAD_RESOLUTION_OUTBOX: &str =
    include_str!("queries/block_dead_resolution_outbox.sql");
pub(super) const CHECK_DEAD_RESOLUTION: &str = include_str!("queries/check_dead_resolution.sql");
pub(super) const READ_DEAD_RESOLUTION_INBOX: &str =
    include_str!("queries/read_dead_resolution_inbox.sql");
pub(super) const READ_DEAD_RESOLUTION_METADATA: &str =
    include_str!("queries/read_dead_resolution_metadata.sql");
pub(super) const READ_DEAD_RESOLUTION_OUTBOX: &str =
    include_str!("queries/read_dead_resolution_outbox.sql");
pub(super) const RESOLVE_DEAD_METADATA: &str = include_str!("queries/resolve_dead_metadata.sql");
pub(super) const CLASSIFY_INBOX: &str = include_str!("queries/classify_inbox.sql");
pub(super) const COUNT_CLAIM_METADATA: &str = include_str!("queries/count_claim_metadata.sql");
pub(super) const INSERT_METADATA: &str = include_str!("queries/insert_metadata.sql");
pub(super) const READ_ACTIVE_BACKLOG_SNAPSHOT: &str =
    include_str!("queries/read_active_backlog_snapshot.sql");
pub(super) const READ_TERMINAL_BACKLOG_SNAPSHOT: &str =
    include_str!("queries/read_terminal_backlog_snapshot.sql");
pub(super) const SELECT_EXPIRED_INBOX: &str = include_str!("queries/select_expired_inbox.sql");
pub(super) const SELECT_STALE_CLAIM: &str = include_str!("queries/select_stale_claim.sql");
pub(super) const SELECT_STALE_INBOX: &str = include_str!("queries/select_stale_inbox.sql");
pub(super) const UPDATE_RETRY_ERRORS: &str = include_str!("queries/update_retry_errors.sql");

pub(super) const CHANGE_COMMAND_EFFECT: &str = include_str!("queries/change_command_effect.sql");
pub(super) const READ_COMMAND_EFFECT: &str = include_str!("queries/read_command_effect.sql");
