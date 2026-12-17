pub(super) const GET_USAGE: &str = include_str!("queries/get_usage.sql");
pub(super) const RESERVE_USAGE: &str = include_str!("queries/reserve_usage.sql");
pub(super) const REFUND_USAGE: &str = include_str!("queries/refund_usage.sql");
pub(super) const INSERT_DRAW: &str = include_str!("queries/insert_draw.sql");
pub(super) const READ_DRAW: &str = include_str!("queries/read_draw.sql");
pub(super) const SET_DRAW_REMAINING: &str = include_str!("queries/set_draw_remaining.sql");
pub(super) const CHECK_DRAW: &str = include_str!("queries/check_draw.sql");
pub(super) const EXPIRE_DRAWS: &str = include_str!("queries/expire_draws.sql");
pub(super) const SELECT_DUE_DRAWS: &str = include_str!("queries/select_due_draws.sql");
pub(super) const READ_INBOX_DRAWS: &str = include_str!("queries/read_inbox_draws.sql");
pub(super) const TRANSITION_DRAW: &str = include_str!("queries/transition_draw.sql");
pub(super) const RECLAIM_DRAW: &str = include_str!("queries/reclaim_draw.sql");
pub(super) const PRUNE_DRAWS: &str = include_str!("queries/prune_draw_operations.sql");
pub(super) const PRUNE_USAGE: &str = include_str!("queries/prune_usage_before.sql");

pub(super) const CHECK_DRAW_TARGET: &str = include_str!("queries/check_draw_target.sql");
pub(super) const CHECK_DRAW_SESSION: &str = include_str!("queries/check_draw_session.sql");
pub(super) const DRAW_SESSION: &str = include_str!("queries/draw_session.sql");
