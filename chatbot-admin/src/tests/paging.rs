use std::time::{Duration, UNIX_EPOCH};

use super::super::paging::utc_seconds;
use super::super::{Paging, PagingError, Since};

fn parse(pairs: &[(&str, &str)], default: usize, max: usize) -> Result<Paging, PagingError> {
    Paging::parse(
        |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| *value)
        },
        default,
        max,
    )
}

#[test]
fn integers_follow_signed_decimal_rules() {
    assert_eq!(parse(&[("limit", "99")], 10, 50).map(|p| p.limit), Ok(50));
    assert_eq!(parse(&[("limit", "+5")], 10, 50).map(|p| p.limit), Ok(5));
    assert_eq!(parse(&[("limit", " ")], 10, 50).map(|p| p.limit), Ok(10));
    assert_eq!(parse(&[("offset", "-0")], 10, 50).map(|p| p.offset), Ok(0));
    assert_eq!(parse(&[("offset", "3")], 10, 50).map(|p| p.offset), Ok(3));
}

#[test]
fn invalid_integers_and_times_are_rejected() {
    for limit in ["0", "-1", "abc", "1e2", "0x10", "99999999999999999999"] {
        assert_eq!(
            parse(&[("limit", limit)], 10, 50),
            Err(PagingError::Limit),
            "{limit}"
        );
    }
    assert_eq!(parse(&[("offset", "-1")], 10, 50), Err(PagingError::Offset));
    assert_eq!(
        parse(&[("since", "2026-03-13")], 10, 50),
        Err(PagingError::Since)
    );
}

#[test]
fn since_converts_offsets_to_utc_seconds() {
    let paging = parse(&[("since", "2026-03-13T01:01:00+09:00")], 10, 50).expect("since");
    assert_eq!(
        paging.since.map(Since::utc_text).as_deref(),
        Some("2026-03-12T16:01:00Z")
    );
    let fraction = Since::parse("1970-01-01T00:00:01.000000500Z").expect("fraction");
    assert_eq!(
        fraction.system_time(),
        UNIX_EPOCH + Duration::from_nanos(1_000_000_500)
    );
    let zero = parse(&[("since", "0001-01-01T09:00:00+09:00")], 10, 50).expect("zero");
    assert_eq!(zero.since, None);
}

#[test]
fn since_rejects_offsets_outside_rfc3339() {
    for text in [
        "2026-03-13T01:00:00+24:00",
        "2026-03-13T01:00:00+09:60",
        "2026-03-13t01:00:00z",
        "2026-03-13T24:00:00Z",
    ] {
        assert_eq!(Since::parse(text), None, "{text}");
    }
}

#[test]
fn utc_text_covers_years_outside_four_digits() {
    assert_eq!(utc_seconds(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_seconds(253_402_300_800), "10000-01-01T00:00:00Z");
    assert_eq!(utc_seconds(-62_167_222_800), "-0001-12-31T23:00:00Z");
    let late = Since::parse("9999-12-31T23:59:59-01:00").expect("late");
    assert_eq!(late.utc_text(), "10000-01-01T00:59:59Z");
}
