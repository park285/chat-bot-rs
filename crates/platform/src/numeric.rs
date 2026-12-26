#[cfg(test)]
mod tests;

use std::iter;

use num_traits::AsPrimitive;

const TEXT_BYTES: usize = 32;

pub fn format_g(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let decimal = Decimal::of(value);
    let exponent = decimal.point - 1;
    if (-4..6).contains(&exponent) {
        decimal.fixed()
    } else {
        decimal.scientific()
    }
}

struct Decimal {
    negative: bool,
    digits: [u8; TEXT_BYTES],
    len: usize,
    point: i32,
}

impl Decimal {
    fn of(value: f64) -> Self {
        let negative = value.is_sign_negative();
        let magnitude = value.abs();
        let mut digits = [0; TEXT_BYTES];
        if magnitude == 0.0 {
            digits[0] = b'0';
            return Self {
                negative,
                digits,
                len: 1,
                point: 1,
            };
        }
        let mut buffer = ryu::Buffer::new();
        let raw = buffer.format_finite(magnitude);
        let (mantissa, exp) = match raw.split_once('e') {
            Some((mantissa, exp)) => (mantissa, exp.parse::<i32>().unwrap_or_default()),
            None => (raw, 0),
        };
        let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let raw_point = i32::try_from(whole.len()).unwrap_or_default() + exp;
        let mut leading_zeros: i32 = 0;
        let mut len = 0;
        for byte in whole.bytes().chain(frac.bytes()) {
            if len == 0 && byte == b'0' {
                leading_zeros += 1;
                continue;
            }
            digits[len] = byte;
            len += 1;
        }
        while len > 1 && digits[len - 1] == b'0' {
            len -= 1;
        }
        Self {
            negative,
            digits,
            len,
            point: raw_point - leading_zeros,
        }
    }

    fn digits(&self) -> &str {
        std::str::from_utf8(&self.digits[..self.len]).expect("ryu digits are ASCII")
    }

    const fn sign(&self) -> &'static str {
        if self.negative { "-" } else { "" }
    }

    fn fixed(&self) -> String {
        let digits = self.digits();
        let zeros = self.point.unsigned_abs() as usize;
        let mut text = String::with_capacity(digits.len() + zeros + 3);
        text.push_str(self.sign());
        match usize::try_from(self.point) {
            Ok(point) if point >= digits.len() => {
                text.push_str(digits);
                text.extend(iter::repeat_n('0', point - digits.len()));
            }
            Ok(point) if point > 0 => {
                text.push_str(&digits[..point]);
                text.push('.');
                text.push_str(&digits[point..]);
            }
            _ => {
                text.push_str("0.");
                text.extend(iter::repeat_n('0', zeros));
                text.push_str(digits);
            }
        }
        text
    }

    fn scientific(&self) -> String {
        let (lead, rest) = self.digits().split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        let exponent = self.point - 1;
        let direction = if exponent < 0 { '-' } else { '+' };
        let magnitude = exponent.unsigned_abs();
        format!("{}{lead}{dot}{rest}e{direction}{magnitude:02}", self.sign())
    }
}

pub fn u64_to_f64(value: u64) -> f64 {
    value.as_()
}

pub fn i64_to_f64(value: i64) -> f64 {
    value.as_()
}

pub fn truncate_i64(value: f64) -> Option<i64> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if (-LIMIT..LIMIT).contains(&value) {
        Some(value.as_())
    } else {
        None
    }
}

pub fn saturating_i64(value: f64) -> i64 {
    value.as_()
}

pub fn saturating_i32(value: f64) -> i32 {
    value.as_()
}
