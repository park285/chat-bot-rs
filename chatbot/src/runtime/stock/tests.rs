use std::time::Duration as StdDuration;

use reqwest::StatusCode;
use time::OffsetDateTime;

use super::{DailyHistory, ErrorKind, TradingDay, tossinvest};
use crate::bot::stock::{GenerateError, SnapshotError};
use crate::integrations::tossinvest::{ApiError, Throttled, TransportError};

fn provider_class(kind: ErrorKind, status: StatusCode) -> (&'static str, &'static str) {
    let api = ApiError {
        operation: "stocks",
        kind,
        status,
        code: None,
        request_id: None,
        retry_after: StdDuration::ZERO,
    };
    let failure = GenerateError::Snapshot(SnapshotError::Stock(tossinvest::Error::Api(api).into()));
    let classified = failure.failure();
    (classified.class(), classified.message_key())
}

#[test]
fn provider_failures_map_to_classes_and_message_keys() {
    let table = [
        (
            ErrorKind::Forbidden,
            StatusCode::FORBIDDEN,
            "ip_forbidden",
            "bot.stock.ip_forbidden",
        ),
        (
            ErrorKind::RateLimited,
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "bot.stock.rate_limited",
        ),
        (
            ErrorKind::BadRequest,
            StatusCode::BAD_REQUEST,
            "provider_bad_request",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::Unauthorized,
            StatusCode::UNAUTHORIZED,
            "provider_unauthorized",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::NotFound,
            StatusCode::NOT_FOUND,
            "provider_not_found",
            "bot.stock.unavailable",
        ),
        (
            ErrorKind::Provider,
            StatusCode::BAD_GATEWAY,
            "provider_provider_error",
            "bot.stock.unavailable",
        ),
    ];
    for (kind, status, class, key) in table {
        assert_eq!(provider_class(kind, status), (class, key), "{kind:?}");
    }
}

#[test]
fn local_rate_limits_are_reported_like_remote_limits() {
    let throttled = tossinvest::Error::Transport {
        operation: "stocks",
        source: TransportError::Throttled(Throttled {
            wait: StdDuration::from_secs(120),
        }),
    };
    let failure = GenerateError::Snapshot(SnapshotError::Price(throttled.into()));
    assert_eq!(failure.failure().class(), "rate_limited");
}

#[test]
fn chart_requests_are_adjusted_daily_pages_with_the_exact_cursor() {
    let cursor = Some(OffsetDateTime::UNIX_EPOCH);
    let request = tossinvest::CandleRequest::from(DailyHistory {
        symbol: "005930".to_owned(),
        count: 200,
        before: cursor,
    });
    assert_eq!(request.interval, tossinvest::CandleInterval::Day);
    assert!(request.adjusted);
    assert_eq!(request.before, cursor);
    assert_eq!(request.count, 200);
    assert_eq!(request.symbol, "005930");
}

#[test]
fn calendar_conversions_keep_trading_ranges_separate_from_auctions() {
    let at = OffsetDateTime::UNIX_EPOCH;
    let session = |offset: i64| {
        Some(tossinvest::Session {
            start: Some(at + time::Duration::hours(offset)),
            end: Some(at + time::Duration::hours(offset + 1)),
            auction_start: Some(at - time::Duration::hours(1)),
            auction_end: Some(at),
        })
    };
    let korean = TradingDay::from(tossinvest::IntegratedHours {
        pre: session(1),
        regular: session(2),
        after: session(3),
    });
    let american = TradingDay::from(tossinvest::UsMarketDay {
        day_market: session(0),
        pre_market: session(1),
        regular_market: session(2),
        after_market: session(3),
        ..tossinvest::UsMarketDay::default()
    });
    assert_eq!(korean.day, None);
    assert_eq!(american.day.expect("day").start, Some(at));
    assert_eq!(
        (american.pre, american.regular, american.after),
        (korean.pre, korean.regular, korean.after)
    );
    let hour = time::Duration::hours(1);
    assert_eq!(korean.pre.expect("pre").start, Some(at + hour));
    assert_eq!(korean.regular.expect("regular").start, Some(at + hour * 2));
    assert_eq!(korean.after.expect("after").end, Some(at + hour * 4));
}
