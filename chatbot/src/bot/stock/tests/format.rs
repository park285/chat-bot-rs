use crate::bot::stock::format::{
    format_amount, format_change, format_market_cap, format_price, format_return, format_signed,
};
use crate::market::Currency;

#[test]
fn display_values_use_grouped_korean_and_dollar_forms() {
    assert_eq!(format_price("256500", Currency::Krw), "256,500원");
    assert_eq!(format_price("35.61", Currency::Usd), "$35.61");
    assert_eq!(
        format_market_cap("1502493600000000", Currency::Krw),
        "1,502조 4,936억"
    );
    assert_eq!(format_market_cap("12345", Currency::Usd), "$12,345");
    assert_eq!(format_return(Some(-29.24)), "-29.24%");
    assert_eq!(format_change(None, Currency::Krw), "전일 대비 데이터 부족");
}

#[test]
fn zero_changes_carry_a_single_plus_sign() {
    assert_eq!(format_signed(0.0, 2), "+0.00");
    assert_eq!(format_signed(-0.0, 2), "+0.00");
    assert_eq!(
        format_change(Some((-0.0, -0.0)), Currency::Usd),
        "+0.00 (+0.00%)"
    );
}

#[test]
fn sub_cent_dollar_amounts_keep_two_significant_digits() {
    assert_eq!(format_amount(0.0042, Currency::Usd), "$0.0042");
    assert_eq!(format_amount(0.001, Currency::Usd), "$0.001");
    assert_eq!(format_amount(0.000_003_7, Currency::Usd), "$0.000004");
    assert_eq!(format_amount(0.004_999, Currency::Usd), "$0.005");
    assert_eq!(format_amount(0.005, Currency::Usd), "$0.01");
    assert_eq!(format_amount(1234.5, Currency::Usd), "$1,234.50");
    assert_eq!(
        format_change(Some((-0.0003, -1.5)), Currency::Usd),
        "-0.0003 (-1.50%)"
    );
}

#[test]
fn values_rounding_to_zero_never_print_a_minus_sign() {
    assert_eq!(format_amount(-0.0, Currency::Usd), "$0.00");
    assert_eq!(format_amount(-0.4, Currency::Krw), "0원");
    assert_eq!(format_signed(-0.001, 2), "+0.00");
    assert_eq!(format_return(Some(-0.004)), "+0.00%");
    assert_eq!(format_signed(-0.006, 2), "-0.01");
}
