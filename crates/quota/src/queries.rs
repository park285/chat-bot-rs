pub const GET_USAGE: &str = include_str!("queries/get_usage.sql");
pub const RESERVE_USAGE: &str = include_str!("queries/reserve_usage.sql");
pub const REFUND_USAGE: &str = include_str!("queries/refund_usage.sql");
pub const INSERT_DRAW: &str = include_str!("queries/insert_draw.sql");
pub const READ_DRAW: &str = include_str!("queries/read_draw.sql");
pub const SET_DRAW_REMAINING: &str = include_str!("queries/set_draw_remaining.sql");
pub const CHECK_DRAW: &str = include_str!("queries/check_draw.sql");
pub const EXPIRE_DRAWS: &str = include_str!("queries/expire_draws.sql");
pub const SELECT_DUE_DRAWS: &str = include_str!("queries/select_due_draws.sql");
pub const READ_INBOX_DRAWS: &str = include_str!("queries/read_inbox_draws.sql");
pub const TRANSITION_DRAW: &str = include_str!("queries/transition_draw.sql");
pub const RECLAIM_DRAW: &str = include_str!("queries/reclaim_draw.sql");
pub const PRUNE_DRAWS: &str = include_str!("queries/prune_draw_operations.sql");
pub const PRUNE_USAGE: &str = include_str!("queries/prune_usage_before.sql");

pub const CHECK_DRAW_TARGET: &str = include_str!("queries/check_draw_target.sql");
pub const CHECK_DRAW_SESSION: &str = include_str!("queries/check_draw_session.sql");
pub const DRAW_SESSION: &str = include_str!("queries/draw_session.sql");
