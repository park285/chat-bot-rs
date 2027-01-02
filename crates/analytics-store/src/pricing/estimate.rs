use time::{Date, Month};

pub(super) const OVERFLOW: &str = "overflow";

pub const fn utc_midnight_ms(year: i32, month: Month, day: u8) -> i64 {
    match Date::from_calendar_date(year, month, day) {
        Ok(date) => date.midnight().assume_utc().unix_timestamp() * 1000,
        Err(_) => panic!("price table date is not a calendar date"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub nanodollars: Option<i64>,
    pub complete: bool,
    pub version: String,
}

impl Estimate {
    pub(super) fn unpriced(version: impl Into<String>) -> Self {
        Self {
            nanodollars: None,
            complete: false,
            version: version.into(),
        }
    }
}

pub(super) fn priced_sum(parts: &[(i64, i64)]) -> Option<i64> {
    parts.iter().try_fold(0_i64, |cost, &(quantity, rate)| {
        quantity
            .checked_mul(rate)
            .and_then(|amount| cost.checked_add(amount))
    })
}
