use crate::bot::stock::filter::{Filter, parse};
use crate::bot::stock::format::{format_change, format_market_cap, format_price, format_return};
use crate::bot::stock::normalize::{is_direct_symbol_query, normalize_name, search_key};
use crate::bot::stock::validate_query;
use crate::integrations::tossinvest::Currency;

#[test]
fn stock_query_validation_and_normalization_hold() {
    assert!(validate_query("삼성전자").is_ok());
    assert!(validate_query("   ").is_err());
    assert!(is_direct_symbol_query("005930"));
    assert!(is_direct_symbol_query("AAPL"));
    assert!(!is_direct_symbol_query("삼성전자"));
    assert_eq!(
        normalize_name(" Samsung  Electronics "),
        "samsungelectronics"
    );
    assert_eq!(search_key("삼성 전자"), "삼성전자");
}

#[test]
fn stock_query_filter_parsing_holds() {
    let plain = parse("삼성전자");
    assert_eq!(plain.name, "삼성전자");
    assert_eq!(plain.filters.len(), 0);

    let filtered = parse("애플 나스닥");
    assert_eq!(filtered.name, "애플");
    assert!(
        filtered
            .filters
            .iter()
            .any(|filter| matches!(filter, Filter::Market(_)))
    );
}

#[test]
fn stock_price_change_return_and_market_cap_formatting_hold() {
    assert_ne!(format_price("72500", Currency::Krw), "");
    assert_ne!(format_price("185.25", Currency::Usd), "");
    assert!(format_change(Some((1.5, 0.8)), Currency::Usd).contains('+'));
    assert!(format_return(Some(-2.34)).starts_with('-'));
    assert_ne!(format_market_cap("400000000000000", Currency::Krw), "");
}
