use thiserror::Error;

pub(super) const MAX_DECIMAL_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum DecimalError {
    #[error("value is not a decimal")]
    NotDecimal,
    #[error("decimal exceeds 64 bytes")]
    TooLong,
    #[error("decimal is not positive")]
    NotPositive,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Exact {
    digits: Vec<u8>,
    scale: usize,
}

impl Exact {
    pub(super) fn truncated_product(&self, other: &Self) -> String {
        let mut product = vec![0_u16; self.digits.len() + other.digits.len()];
        for (left_index, left) in self.digits.iter().rev().enumerate() {
            let mut carry = 0_u16;
            for (right_index, right) in other.digits.iter().rev().enumerate() {
                let slot = &mut product[left_index + right_index];
                let value = *slot + u16::from(*left) * u16::from(*right) + carry;
                *slot = value % 10;
                carry = value / 10;
            }
            product[left_index + other.digits.len()] += carry;
        }
        let integer: String = product
            .iter()
            .skip(self.scale + other.scale)
            .rev()
            .skip_while(|digit| **digit == 0)
            .map(|digit| char::from(b'0' + u8::try_from(*digit).unwrap_or(0)))
            .collect();
        if integer.is_empty() {
            "0".to_owned()
        } else {
            integer
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Parsed {
    pub(super) value: f64,
    pub(super) exact: Exact,
}

pub(super) fn parse_parts(text: &str, positive: bool) -> Result<(f64, &str, &str), DecimalError> {
    let text = text.trim();
    if text.len() > MAX_DECIMAL_BYTES {
        return Err(DecimalError::TooLong);
    }
    let unsigned = text.trim_prefix(['+', '-']);
    let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if integer.len() + fraction.len() == 0 || !all_digits(integer) || !all_digits(fraction) {
        return Err(DecimalError::NotDecimal);
    }
    let parsed: f64 = text.parse().map_err(|_| DecimalError::NotDecimal)?;
    let value = if parsed == 0.0 { 0.0 } else { parsed };
    if positive && value <= 0.0 {
        return Err(DecimalError::NotPositive);
    }
    Ok((value, integer, fraction))
}

pub(super) fn parse(text: &str, positive: bool) -> Result<Parsed, DecimalError> {
    let (value, integer, fraction) = parse_parts(text, positive)?;
    let digits: Vec<u8> = integer
        .bytes()
        .chain(fraction.bytes())
        .map(|digit| digit - b'0')
        .collect();
    Ok(Parsed {
        value,
        exact: Exact {
            digits,
            scale: fraction.len(),
        },
    })
}
