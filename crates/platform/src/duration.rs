#[cfg(test)]
mod tests;

use std::time::Duration;

const LIMIT: u64 = 1 << 63;
const NANOS_PER_SECOND: u128 = 1_000_000_000;
const UNITS: [(&str, u64); 8] = [
    ("ns", 1),
    ("us", 1_000),
    ("\u{b5}s", 1_000),
    ("\u{3bc}s", 1_000),
    ("ms", 1_000_000),
    ("s", 1_000_000_000),
    ("m", 60_000_000_000),
    ("h", 3_600_000_000_000),
];

pub fn format(duration: Duration) -> String {
    let nanos = duration.as_nanos();
    match nanos {
        0 => "0s".to_owned(),
        1..1_000 => format!("{nanos}ns"),
        1_000..1_000_000 => format!("{}\u{b5}s", decimal(nanos, 3)),
        1_000_000..NANOS_PER_SECOND => format!("{}ms", decimal(nanos, 6)),
        _ => clock(nanos),
    }
}

fn clock(nanos: u128) -> String {
    let seconds = nanos / NANOS_PER_SECOND;
    let fraction = decimal(
        seconds % 60 * NANOS_PER_SECOND + nanos % NANOS_PER_SECOND,
        9,
    );
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 {
        format!("{hours}h{minutes}m{fraction}s")
    } else if minutes > 0 {
        format!("{minutes}m{fraction}s")
    } else {
        format!("{fraction}s")
    }
}

fn decimal(value: u128, places: usize) -> String {
    let unit = 10_u128.pow(u32::try_from(places).unwrap_or(u32::MAX));
    let (whole, rest) = (value / unit, value % unit);
    if rest == 0 {
        return whole.to_string();
    }
    let digits = format!("{rest:0places$}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

pub fn parse(text: &str) -> Option<i64> {
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if body == "0" {
        return Some(0);
    }
    if body.is_empty() {
        return None;
    }
    let mut rest = body;
    let mut total: u64 = 0;
    while !rest.is_empty() {
        let (value, after) = component(rest)?;
        total = total.checked_add(value).filter(|sum| *sum <= LIMIT)?;
        rest = after;
    }
    if negative {
        0_i64.checked_sub_unsigned(total)
    } else {
        i64::try_from(total).ok()
    }
}

fn component(text: &str) -> Option<(u64, &str)> {
    let (whole, rest) = leading_digits(text);
    let (fraction, rest) = rest.strip_prefix('.').map_or(("", rest), leading_digits);
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let (unit, rest) = UNITS
        .into_iter()
        .find_map(|(unit, nanos)| rest.strip_prefix(unit).map(|rest| (nanos, rest)))?;
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().ok()?
    };
    let value = whole
        .checked_mul(unit)?
        .checked_add(fraction_nanos(fraction, unit))?;
    Some((value, rest))
}

fn fraction_nanos(digits: &str, unit: u64) -> u64 {
    digits.bytes().rev().fold(0, |carry, digit| {
        (u64::from(digit - b'0') * unit + carry) / 10
    })
}

fn leading_digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(u8::is_ascii_digit).count())
}
