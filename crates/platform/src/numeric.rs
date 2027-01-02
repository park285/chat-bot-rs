#[cfg(test)]
mod tests;

use std::iter;

const MANTISSA_BITS: u64 = 52;
const EXPONENT_MASK: u64 = 0x7ff;
const EXPONENT_BIAS: u64 = 1023;
const INTEGER_BITS: u64 = 64;
const TEXT_BYTES: usize = 32;
const TWO_POW_32: f64 = 4_294_967_296.0;

pub fn push_grouped_integer(output: &mut String, integer: &str) {
    if !integer.is_ascii() {
        output.push_str(integer);
        return;
    }
    let (lead, groups) = integer.as_bytes().as_rchunks::<3>();
    output.push_str(&integer[..lead.len()]);
    for (index, group) in groups.iter().enumerate() {
        if index != 0 || !lead.is_empty() {
            output.push(',');
        }
        output.extend(group.iter().copied().map(char::from));
    }
}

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

pub const fn u64_to_f64(value: u64) -> f64 {
    let high = (value >> 32) as u32 as f64 * TWO_POW_32;
    let low = (value & 0xffff_ffff) as u32 as f64;
    high + low
}

pub const fn i64_to_f64(value: i64) -> f64 {
    let magnitude = u64_to_f64(value.unsigned_abs());
    if value < 0 { -magnitude } else { magnitude }
}

pub fn truncate_i64(value: f64) -> Option<i64> {
    let bits = value.to_bits();
    let exponent = (bits >> MANTISSA_BITS) & EXPONENT_MASK;
    let Some(power) = exponent.checked_sub(EXPONENT_BIAS) else {
        return Some(0);
    };
    if power >= INTEGER_BITS {
        return None;
    }
    let significand = (bits & ((1 << MANTISSA_BITS) - 1)) | (1 << MANTISSA_BITS);
    let magnitude = if power >= MANTISSA_BITS {
        significand << (power - MANTISSA_BITS)
    } else {
        significand >> (MANTISSA_BITS - power)
    };
    if value.is_sign_negative() {
        0_i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
}

pub fn saturating_i64(value: f64) -> i64 {
    if value.is_nan() {
        return 0;
    }
    truncate_i64(value).unwrap_or_else(|| {
        if value.is_sign_negative() {
            i64::MIN
        } else {
            i64::MAX
        }
    })
}

pub fn saturating_i32(value: f64) -> i32 {
    let wide = saturating_i64(value);
    i32::try_from(wide).unwrap_or(if wide < 0 { i32::MIN } else { i32::MAX })
}
