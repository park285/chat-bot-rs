use std::time::{Duration, SystemTime};

use iris_client::REPLY_AUTOMATIC_REPLAY_HORIZON;

use crate::mentioninbox::Claim;

pub const PREPARE_WINDOW: Duration = Duration::from_hours(1);

fn elapsed_since(start: SystemTime, window: Duration, now: SystemTime) -> bool {
    start
        .checked_add(window)
        .is_some_and(|deadline| now >= deadline)
}

pub fn retry_expired(claim: &Claim, now: SystemTime) -> bool {
    let start = claim.first_attempt_at.unwrap_or(claim.created_at);
    elapsed_since(start, REPLY_AUTOMATIC_REPLAY_HORIZON, now)
}

pub fn prepare_expired(claim: &Claim, now: SystemTime) -> bool {
    elapsed_since(claim.created_at, PREPARE_WINDOW, now)
}
