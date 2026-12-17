use crate::market::Currency;

pub(super) fn grouped_decimal(value: &str) -> String {
    let (sign, unsigned) = match value.as_bytes().first() {
        Some(b'+' | b'-') => value.split_at(1),
        _ => ("", value),
    };
    let (integer, fraction) = match unsigned.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (unsigned, None),
    };
    let mut grouped = String::with_capacity(value.len() + integer.len() / 3 + 1);
    grouped.push_str(sign);
    if integer.is_ascii() {
        let lead = match integer.len() % 3 {
            0 => 3.min(integer.len()),
            lead => lead,
        };
        grouped.push_str(&integer[..lead]);
        for start in (lead..integer.len()).step_by(3) {
            grouped.push(',');
            grouped.push_str(&integer[start..start + 3]);
        }
    } else {
        grouped.push_str(integer);
    }
    if let Some(fraction) = fraction {
        grouped.push('.');
        grouped.push_str(fraction);
    }
    grouped
}

const MAX_USD_DECIMALS: usize = 6;

fn has_nonzero_digit(text: &str) -> bool {
    text.bytes().any(|byte| matches!(byte, b'1'..=b'9'))
}

pub(super) fn fixed(value: f64, decimals: usize) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let text = format!("{value:.decimals$}");
    match text.strip_prefix('-') {
        Some(unsigned) if !has_nonzero_digit(unsigned) => unsigned.to_owned(),
        _ => text,
    }
}

fn sub_cent(value: f64) -> Option<String> {
    let first = (currency_decimals(Currency::Usd) + 1..=MAX_USD_DECIMALS)
        .find(|&decimals| has_nonzero_digit(&fixed(value, decimals)))?;
    let precise = fixed(value, (first + 1).min(MAX_USD_DECIMALS));
    Some(
        precise
            .strip_suffix('0')
            .map_or_else(|| precise.clone(), str::to_owned),
    )
}

fn amount_text(value: f64, currency: Currency) -> String {
    let text = fixed(value, currency_decimals(currency));
    if currency == Currency::Usd && !has_nonzero_digit(&text) {
        return sub_cent(value).unwrap_or(text);
    }
    text
}

fn signed(value: f64, text: &str) -> String {
    if value.is_nan() || text.starts_with(['-', '+']) {
        grouped_decimal(text)
    } else {
        format!("+{}", grouped_decimal(text))
    }
}

fn with_currency(amount: &str, currency: Currency) -> String {
    match currency {
        Currency::Krw => format!("{amount}원"),
        Currency::Usd => format!("${amount}"),
    }
}

pub(super) fn format_price(text: &str, currency: Currency) -> String {
    with_currency(&grouped_decimal(text.trim()), currency)
}

const fn currency_decimals(currency: Currency) -> usize {
    match currency {
        Currency::Krw => 0,
        Currency::Usd => 2,
    }
}

pub(super) fn format_amount(value: f64, currency: Currency) -> String {
    with_currency(&grouped_decimal(&amount_text(value, currency)), currency)
}

pub(super) fn format_signed(value: f64, decimals: usize) -> String {
    signed(value, &fixed(value, decimals))
}

pub(super) fn format_change(change: Option<(f64, f64)>, currency: Currency) -> String {
    let Some((change, percent)) = change else {
        return "전일 대비 데이터 부족".to_owned();
    };
    let suffix = match currency {
        Currency::Krw => "원",
        Currency::Usd => "",
    };
    format!(
        "{}{suffix} ({}%)",
        signed(change, &amount_text(change, currency)),
        format_signed(percent, 2)
    )
}

pub(super) fn format_return(value: Option<f64>) -> String {
    value.map_or_else(
        || "데이터 부족".to_owned(),
        |value| format!("{}%", format_signed(value, 2)),
    )
}

pub(super) fn format_market_cap(digits: &str, currency: Currency) -> String {
    match currency {
        Currency::Usd => format!("${}", grouped_decimal(digits)),
        Currency::Krw => korean_won(digits),
    }
}

pub(super) fn korean_won(value: &str) -> String {
    let digits = value.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if digits.len() <= 8 {
        return format!("{}원", grouped_decimal(digits));
    }
    let eok_start = digits.len().saturating_sub(12);
    let eok_end = digits.len() - 8;
    let jo = digits[..eok_start].trim_start_matches('0');
    let eok = digits[eok_start..eok_end].trim_start_matches('0');
    let parts: Vec<String> = [(jo, "조"), (eok, "억")]
        .into_iter()
        .filter(|(part, _)| !part.is_empty())
        .map(|(part, unit)| format!("{}{unit}", grouped_decimal(part)))
        .collect();
    if parts.is_empty() {
        return "0원".to_owned();
    }
    parts.join(" ")
}
