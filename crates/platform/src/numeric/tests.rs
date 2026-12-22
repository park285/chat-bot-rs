use super::{i64_to_f64, saturating_i32, saturating_i64, truncate_i64, u64_to_f64};

#[test]
fn truncation_drops_the_fraction_toward_zero() {
    let cases = [
        (0.0, Some(0)),
        (-0.0, Some(0)),
        (0.999_999, Some(0)),
        (-0.5, Some(0)),
        (3.9, Some(3)),
        (-3.9, Some(-3)),
        (12_345.0, Some(12_345)),
        (4_503_599_627_370_497.0, Some(4_503_599_627_370_497)),
        (f64::MIN_POSITIVE, Some(0)),
        (f64::from_bits(1), Some(0)),
    ];
    for (value, expected) in cases {
        assert_eq!(truncate_i64(value), expected, "{value:e}");
    }
}

#[test]
fn values_outside_the_i64_range_are_rejected() {
    let below_two_pow_63 = f64::from_bits(0x43df_ffff_ffff_ffff);
    let two_pow_63 = 9_223_372_036_854_775_808.0;
    let cases = [
        (below_two_pow_63, Some(9_223_372_036_854_774_784)),
        (two_pow_63, None),
        (-two_pow_63, Some(i64::MIN)),
        (f64::from_bits(0xc3e0_0000_0000_0001), None),
        (1e19, None),
        (-1e300, None),
        (f64::MAX, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
        (f64::NAN, None),
    ];
    for (value, expected) in cases {
        assert_eq!(truncate_i64(value), expected, "{value:e}");
    }
}

#[test]
fn saturating_conversions_clamp_out_of_range_values_and_map_nan_to_zero() {
    let cases = [
        (0.0, 0, 0),
        (-0.0, 0, 0),
        (3.9, 3, 3),
        (-3.9, -3, -3),
        (2_147_483_647.5, 2_147_483_647, i32::MAX),
        (2_147_483_648.0, 2_147_483_648, i32::MAX),
        (-2_147_483_649.0, -2_147_483_649, i32::MIN),
        (9_223_372_036_854_775_808.0, i64::MAX, i32::MAX),
        (-9_223_372_036_854_775_808.0, i64::MIN, i32::MIN),
        (-1e300, i64::MIN, i32::MIN),
        (f64::MAX, i64::MAX, i32::MAX),
        (f64::INFINITY, i64::MAX, i32::MAX),
        (f64::NEG_INFINITY, i64::MIN, i32::MIN),
        (f64::NAN, 0, 0),
    ];
    for (value, wide, narrow) in cases {
        assert_eq!(saturating_i64(value), wide, "{value:e}");
        assert_eq!(saturating_i32(value), narrow, "{value:e}");
    }
}

#[test]
fn integers_become_the_nearest_float_with_ties_to_even() {
    let unsigned: [(u64, f64); 5] = [
        (0, 0.0),
        (1_766_417_123, 1_766_417_123.0),
        (9_007_199_254_740_993, 9_007_199_254_740_992.0),
        (9_007_199_254_740_995, 9_007_199_254_740_996.0),
        (u64::MAX, 18_446_744_073_709_551_616.0),
    ];
    for (value, expected) in unsigned {
        assert_eq!(u64_to_f64(value).to_bits(), expected.to_bits(), "{value}");
    }
    let signed: [(i64, f64); 7] = [
        (0, 0.0),
        (1_766_417_123, 1_766_417_123.0),
        (-1_766_417_123, -1_766_417_123.0),
        (-9_007_199_254_740_993, -9_007_199_254_740_992.0),
        (-9_007_199_254_740_995, -9_007_199_254_740_996.0),
        (i64::MAX, 9_223_372_036_854_775_808.0),
        (i64::MIN, -9_223_372_036_854_775_808.0),
    ];
    for (value, expected) in signed {
        assert_eq!(i64_to_f64(value).to_bits(), expected.to_bits(), "{value}");
    }
}
