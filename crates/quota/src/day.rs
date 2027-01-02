use std::time::SystemTime;

use chatbot_features::types::KST;
use time::{Date, OffsetDateTime};

pub fn kst_today(now: SystemTime) -> Date {
    OffsetDateTime::from(now).to_offset(KST).date()
}
