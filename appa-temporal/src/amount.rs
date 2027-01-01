//! An exact decimal amount, for running totals. A binary float would let three spends of 0.1
//! exceed a cap of 0.3; a fixed point of nine fractional digits does not.

use serde::Deserialize;

/// A decimal in billionths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "toml::Value")]
pub struct Amount(i128);

const DIGITS: u32 = 9;

impl Amount {
    pub const ZERO: Amount = Amount(0);

    /// A JSON number, or a string holding one. Exact up to nine fractional digits; anything
    /// more precise, or out of range, is no amount.
    pub fn of(value: &serde_json::Value) -> Option<Amount> {
        match value {
            serde_json::Value::Number(number) => Amount::parse(&number.to_string()),
            serde_json::Value::String(text) => Amount::parse(text),
            _ => None,
        }
    }

    pub fn checked_add(self, other: Amount) -> Option<Amount> {
        self.0.checked_add(other.0).map(Amount)
    }

    fn parse(text: &str) -> Option<Amount> {
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let (negative, mantissa) = match mantissa.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, mantissa),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let decimal = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if whole.is_empty() || !decimal(whole) || !decimal(fraction) {
            return None;
        }
        let digits = format!("{whole}{fraction}");
        // The value is `digits` × 10^(exponent − |fraction|), so in billionths the shift is:
        let shift = exponent
            .checked_sub(i32::try_from(fraction.len()).ok()?)?
            .checked_add(DIGITS as i32)?;
        let digits = match usize::try_from(-shift) {
            // Finer than a billionth: exact only when the dropped digits are zeros.
            Ok(dropped) => {
                let kept = digits.len().checked_sub(dropped)?;
                digits[kept..]
                    .bytes()
                    .all(|byte| byte == b'0')
                    .then(|| &digits[..kept])?
            }
            Err(_) => &digits[..],
        };
        let magnitude = match digits {
            "" => 0,
            digits => digits.parse::<i128>().ok()?,
        }
        .checked_mul(10i128.checked_pow(u32::try_from(shift.max(0)).ok()?)?)?;
        Some(Amount(if negative { -magnitude } else { magnitude }))
    }
}

impl TryFrom<toml::Value> for Amount {
    type Error = String;

    fn try_from(value: toml::Value) -> Result<Amount, String> {
        let text = match &value {
            toml::Value::Integer(integer) => integer.to_string(),
            toml::Value::Float(float) => float.to_string(),
            toml::Value::String(text) => text.clone(),
            _ => return Err("an amount is a number or a string holding one".to_string()),
        };
        Amount::parse(&text).ok_or_else(|| format!("{text:?} is not a decimal with at most {DIGITS} fractional digits"))
    }
}

impl std::fmt::Display for Amount {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let scale = 10u128.pow(DIGITS);
        let magnitude = self.0.unsigned_abs();
        let sign = if self.0 < 0 { "-" } else { "" };
        let whole = magnitude / scale;
        let fraction = format!("{:0width$}", magnitude % scale, width = DIGITS as usize);
        match fraction.trim_end_matches('0') {
            "" => write!(formatter, "{sign}{whole}"),
            fraction => write!(formatter, "{sign}{whole}.{fraction}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn amount(value: serde_json::Value) -> Option<String> {
        Amount::of(&value).map(|amount| amount.to_string())
    }

    #[test]
    fn decimals_parse_exactly_and_refuse_what_they_cannot_hold() {
        assert_eq!(amount(json!(12)), Some("12".into()));
        assert_eq!(amount(json!(-0.25)), Some("-0.25".into()));
        assert_eq!(amount(json!("19.990")), Some("19.99".into()));
        assert_eq!(amount(json!(1.5e3)), Some("1500".into()));
        assert_eq!(amount(json!("25e-3")), Some("0.025".into()));
        assert_eq!(amount(json!("1.0000000001")), None, "a tenth of a billionth is lost");
        assert_eq!(
            amount(json!("1.5000000000")),
            Some("1.5".into()),
            "trailing zeros are not"
        );
        assert_eq!(amount(json!("1e40")), None);
        assert_eq!(amount(json!("1e-2147483648")), None);
        assert_eq!(amount(json!(".5")), None);
        assert_eq!(amount(json!("12 USD")), None);
        assert_eq!(amount(json!(true)), None);
        let tenth = Amount::of(&json!(0.1)).unwrap();
        let sum = tenth.checked_add(tenth).and_then(|sum| sum.checked_add(tenth)).unwrap();
        assert_eq!(sum, Amount::of(&json!(0.3)).unwrap());
    }
}
