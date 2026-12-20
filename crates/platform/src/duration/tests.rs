use std::time::Duration;

use super::{format, parse};

#[test]
fn parses_and_formats_durations() {
    assert_eq!(parse("0"), Some(0));
    assert_eq!(parse("1m30s"), Some(90_000_000_000));
    assert_eq!(parse("-1.5s"), Some(-1_500_000_000));
    assert_eq!(parse("30sec"), None);
    assert_eq!(format(Duration::ZERO), "0s");
    assert_eq!(format(Duration::from_millis(1500)), "1.5s");
    assert_eq!(format(Duration::from_secs(3661)), "1h1m1s");
}

#[test]
fn signed_bounds_and_fractional_components_preserve_precision() {
    assert_eq!(parse("-2562047h47m16.854775808s"), Some(i64::MIN));
    assert_eq!(parse("2562047h47m16.854775807s"), Some(i64::MAX));
    assert_eq!(parse(".00000000001h"), Some(36));
    assert_eq!(parse("1us2µs3μs"), Some(6_000));
    for zero in ["0", "+0", "-0"] {
        assert_eq!(parse(zero), Some(0), "{zero}");
    }
}

#[test]
fn durations_reject_empty_segments_duplicate_signs_and_overflows() {
    for invalid in [
        "",
        "+",
        "-",
        "+-0",
        "-+0",
        "++0",
        "--0",
        ".",
        "1",
        "1ms.",
        "2562048h",
        "2562047h47m16.854775808s",
        "-9223372036854775809ns",
        "1h+30m",
    ] {
        assert_eq!(parse(invalid), None, "{invalid}");
    }
}
