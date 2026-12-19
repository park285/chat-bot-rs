use time::{Duration, OffsetDateTime};

use crate::stock::indicators::{CandlePoint, period_returns, price_range};

fn ladder(count: u32) -> Vec<CandlePoint> {
    let start = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("fixture time is valid");
    (1..=count)
        .map(|step| {
            let value = f64::from(step);
            CandlePoint {
                time: start + Duration::days(i64::from(step)),
                open: value,
                high: value + 2.0,
                low: value - 1.0,
                close: value,
                volume: value,
            }
        })
        .collect()
}

fn assert_close(actual: Option<f64>, expected: f64) {
    let actual = actual.expect("return is available");
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

#[test]
fn returns_compare_against_closes_at_each_horizon() {
    let returns = period_returns(506.0, &ladder(253));
    assert_close(returns.week, (506.0 / 248.0 - 1.0) * 100.0);
    assert_close(returns.month, (506.0 / 232.0 - 1.0) * 100.0);
    assert_close(returns.quarter, (506.0 / 190.0 - 1.0) * 100.0);
    assert_close(returns.year, 50_500.0);
}

#[test]
fn range_spans_the_last_252_sessions() {
    assert_eq!(price_range(&ladder(253)), Some((255.0, 1.0)));
    assert_eq!(price_range(&ladder(3)), Some((5.0, 0.0)));
    assert_eq!(price_range(&[]), None);
}
