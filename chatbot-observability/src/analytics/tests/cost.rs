use crate::analytics::aggregate::numeric::usd;

#[test]
fn cost_is_the_exact_decimal_without_trailing_zeros() {
    let cases: [(u128, &str); 9] = [
        (0, "0"),
        (1, "0.0000000005"),
        (2, "0.000000001"),
        (3, "0.0000000015"),
        (20, "0.00000001"),
        (2_000_000_000, "1"),
        (1_999_999_998, "0.999999999"),
        (24_717_751_539_723, "12358.8757698615"),
        (
            200_000_000_000_000_000_000_000_000_000,
            "100000000000000000000",
        ),
    ];
    for (halves, expected) in cases {
        assert_eq!(usd(halves).as_deref(), Some(expected), "{halves}");
    }
}

#[test]
fn cost_beyond_the_integer_range_has_no_string() {
    assert_eq!(usd(u128::MAX), None);
}
