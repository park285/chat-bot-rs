use super::{BudgetPolicy, Thresholds, Timestamp, TimestampError, exact_f64};

#[test]
fn timestamp_reformats_rfc3339_nano() {
    let cases = [
        ("2026-12-03T01:02:03Z", "2026-12-03T01:02:03Z"),
        ("2026-12-03T01:02:03.100Z", "2026-12-03T01:02:03.1Z"),
        ("2026-12-03T01:02:03.000Z", "2026-12-03T01:02:03Z"),
        (
            "2026-12-03T01:02:03.1234567891234Z",
            "2026-12-03T01:02:03.123456789Z",
        ),
        ("2026-12-03T01:02:03+00:00", "2026-12-03T01:02:03Z"),
        ("2026-12-03T01:02:03-00:00", "2026-12-03T01:02:03Z"),
        ("2026-12-03T01:02:03.5-03:30", "2026-12-03T01:02:03.5-03:30"),
        ("0000-01-01T00:00:00+01:00", "0000-01-01T00:00:00+01:00"),
    ];
    for (input, want) in cases {
        let parsed = Timestamp::parse(input).unwrap();
        assert_eq!(parsed.format().unwrap(), want, "{input}");
    }
}

#[test]
fn timestamp_rejects_malformed_layouts() {
    for input in [
        "2026-02-29T00:00:00Z",
        "2026-12-03t01:02:03Z",
        "2026-12-03T01:02:03z",
        "2026-12-03T24:00:00Z",
        "2026-12-03T23:59:60Z",
        "2026-12-03T1:02:03Z",
        "2026-12-03T01:02:03,5Z",
        "2026-12-03T01:02:03+24:00",
        "2026-12-03T01:02:03+0900",
        "2026-12-03T01:02:03.Z",
        "",
    ] {
        assert_eq!(
            Timestamp::parse(input),
            Err(TimestampError::Syntax),
            "{input}"
        );
    }
}

#[test]
fn zero_timestamp_is_year_one() {
    let zero = Timestamp::default();
    assert!(zero.is_zero());
    assert_eq!(zero.format().unwrap(), "0001-01-01T00:00:00Z");
    assert!(
        Timestamp::parse("0001-01-01T09:00:00+09:00")
            .unwrap()
            .is_zero()
    );
}

#[test]
fn truncate_millis_drops_sub_millisecond_digits() {
    let stamp = Timestamp::parse("2026-12-03T01:02:03.123456789Z").unwrap();
    assert_eq!(
        stamp.truncate_millis().format().unwrap(),
        "2026-12-03T01:02:03.123Z"
    );
}

#[test]
fn exact_f64_rounds_to_nearest_even() {
    assert!((exact_f64(9_007_199_254_740_993) - 9_007_199_254_740_992.0).abs() < f64::EPSILON);
    assert!((exact_f64(-1_764_000_000) + 1_764_000_000.0).abs() < f64::EPSILON);
    assert!((exact_f64(i64::MIN) + 9_223_372_036_854_775_808.0).abs() < f64::EPSILON);
}

#[test]
fn thresholds_match_the_budget_policy() {
    let policy = BudgetPolicy::default();
    assert_eq!(
        policy.thresholds(400_000, true),
        Thresholds {
            hard: 370_904,
            soft: 220_000,
            emergency: 368_904,
        }
    );
    assert_eq!(
        policy.thresholds(10_000, false),
        Thresholds {
            hard: -6096,
            soft: -10_096,
            emergency: -8096,
        }
    );
}
