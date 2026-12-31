use std::time::Duration;

use chatbot_platform::sqlite::from_unix_ms;
use time::Month;

use super::{LUNA, SOL, day};
use crate::pricing::{TokenPrice, latest_price};
use crate::snapshot::Window;

#[test]
fn windows_bound_their_series() {
    for (value, window) in [
        ("24h", Window::Day),
        ("7d", Window::Week),
        ("30d", Window::Month),
    ] {
        assert_eq!(value.parse::<Window>(), Ok(window));
        assert_eq!(window.as_str(), value);
        assert!(window.span_ms() / window.bucket_ms() <= 288);
    }
    let rejected = "all".parse::<Window>().expect_err("unbounded window");
    assert_eq!(rejected.to_string(), "window must be 24h, 7d, or 30d");
}

#[test]
fn latest_price_uses_the_effective_window_regardless_of_order() {
    let first = day(2026, Month::September, 1);
    let next = first + super::DAY_MS;
    let price = |model, since_ms, version| TokenPrice {
        model,
        since_ms,
        input: 0,
        cached_input: 0,
        cache_write: 0,
        output: 0,
        long_context_above: 0,
        version,
    };
    let prices = [
        price(LUNA, next, "new"),
        price(SOL, next, "other"),
        price(LUNA, first, "old"),
    ];
    let at = |ms: i64, nanos: i64| {
        let base = from_unix_ms(ms);
        let shift = Duration::from_nanos(nanos.unsigned_abs());
        if nanos < 0 {
            base - shift
        } else {
            base + shift
        }
    };
    for (started_at, want) in [
        (at(first, -1), None),
        (at(first, 0), Some("old")),
        (at(next, -1), Some("old")),
        (at(next, 0), Some("new")),
        (at(next + super::HOUR_MS, 0), Some("new")),
    ] {
        let version = latest_price(&prices, LUNA, started_at).map(|price| price.version);
        assert_eq!(version, want);
    }
    assert_eq!(latest_price(&prices, "unknown", at(next, 0)), None);
}

#[test]
fn price_dates_are_utc_midnights() {
    assert_eq!(day(2026, Month::October, 1), 1_790_812_800_000);
    assert_eq!(day(2027, Month::January, 1), 1_798_761_600_000);
}
