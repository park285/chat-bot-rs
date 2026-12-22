use std::time::Duration as StdDuration;

use reqwest::StatusCode;
use time::OffsetDateTime;

use super::{ErrorKind, TradingDay, tossinvest};
use crate::integrations::tossinvest::{ApiError, Throttled, TransportError};
use crate::stock::{GenerateError, SnapshotError};

fn provider_class(kind: ErrorKind, status: StatusCode) -> (&'static str, &'static str) {
    let api = ApiError {
        operation: "stocks",
        kind,
        status,
        code: None,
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
fn calendar_conversions_keep_each_session_in_its_own_slot() {
    let at = OffsetDateTime::UNIX_EPOCH;
    let session = |offset: i64| {
        Some(tossinvest::Session {
            start: Some(at + time::Duration::hours(offset)),
            end: Some(at + time::Duration::hours(offset + 1)),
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
