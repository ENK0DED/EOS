//! `decimal.Decimal` for the operations python-dateutil performs on numeric tokens
//! (`dateutil/parser/_parser.py`: `_to_decimal`, comparisons with `int`, `int(value)`,
//! `value % 1` and `60 * (value % 1)`), under Python's default context: 28 significant
//! digits, `ROUND_HALF_EVEN`, `Emin = -999999`, traps on `InvalidOperation`.
//!
//! The results of `%` and `*` are rounded to the context as `mpdecimal` rounds them
//! (`mpd_qfinalize`): `Decimal("0.999999999999999999999999999999") % 1` is
//! `1.000000000000000000000000000`. A quotient of more than 28 digits makes `%` raise
//! `InvalidOperation([<class 'decimal.DivisionImpossible'>])`. Tokens never carry an
//! exponent or a sign, and the remainder is below one, so overflow cannot occur.

use std::cmp::Ordering;

use crate::error::{Kind, PyError, PyResult};
use crate::pyint::BigInt;
use crate::pystr;

/// Precision of the default context.
const PREC: usize = 28;
/// `Emin` of the default context.
const EMIN: i64 = -999_999;
/// `Etiny = Emin - prec + 1`: the smallest exponent of a subnormal result.
const ETINY: i64 = EMIN - PREC as i64 + 1;

/// A finite non-negative decimal: `coefficient * 10**exponent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decimal {
    /// Coefficient digits (0..=9), most significant first, no leading zero; empty is 0.
    digits: Vec<u8>,
    /// Exponent.
    exponent: i64,
}

impl Decimal {
    /// `dateutil`'s `_to_decimal(val)` for a token: decimal digits (any script) with at
    /// most one point.
    ///
    /// # Errors
    ///
    /// `ValueError: Could not convert <val> to decimal` for everything else, also for
    /// `inf` and `nan` (which `Decimal` accepts and `_to_decimal` rejects as not finite).
    /// The cause is the error `_to_decimal` raised it from: `ValueError: Converted decimal
    /// value is infinite or NaN` for those words, otherwise `decimal.InvalidOperation`.
    /// (The tokenizer of dateutil cuts tokens into digits, points and letters, so
    /// exponents, signs and underscores, which `Decimal` would accept, never reach here.)
    pub fn from_token(s: &str) -> PyResult<Decimal> {
        let error = || {
            let word = s.trim().trim_start_matches(['+', '-']).to_ascii_lowercase();
            let cause = if matches!(word.as_str(), "inf" | "infinity" | "nan" | "snan") {
                PyError::value("Converted decimal value is infinite or NaN")
            } else {
                PyError::new(
                    Kind::InvalidOperation,
                    "[<class 'decimal.ConversionSyntax'>]",
                )
            };
            PyError::value(format!("Could not convert {s} to decimal")).from_cause(cause)
        };
        let (int, frac) = match s.split_once('.') {
            Some((a, b)) => (a, b),
            None => (s, ""),
        };
        let mut digits = Vec::with_capacity(s.len());
        for c in int.chars().chain(frac.chars()) {
            digits.push(pystr::decimal_value(c).ok_or_else(error)? as u8);
        }
        if digits.is_empty() {
            return Err(error());
        }
        let exponent = -(pystr::len(frac) as i64);
        Ok(Self::normalized(digits, exponent))
    }

    fn normalized(mut digits: Vec<u8>, exponent: i64) -> Decimal {
        let zeros = digits.iter().take_while(|&&d| d == 0).count();
        digits.drain(..zeros);
        Decimal { digits, exponent }
    }

    /// `bool(value)`.
    pub fn is_nonzero(&self) -> bool {
        !self.digits.is_empty()
    }

    /// Digits of the integral part (`int(value)` as ASCII), possibly empty.
    fn int_digits(&self) -> Vec<u8> {
        if self.exponent >= 0 {
            let mut out: Vec<u8> = self.digits.iter().map(|d| b'0' + d).collect();
            if !out.is_empty() {
                out.extend(std::iter::repeat_n(b'0', self.exponent as usize));
            }
            out
        } else {
            let keep = self.digits.len() as i64 + self.exponent;
            if keep <= 0 {
                Vec::new()
            } else {
                self.digits[..keep as usize]
                    .iter()
                    .map(|d| b'0' + d)
                    .collect()
            }
        }
    }

    fn has_fraction(&self) -> bool {
        if self.exponent >= 0 {
            return false;
        }
        let keep = (self.digits.len() as i64 + self.exponent).max(0) as usize;
        self.digits[keep..].iter().any(|&d| d != 0)
    }

    /// `int(value)` (truncation).
    pub fn trunc(&self) -> BigInt {
        BigInt::from_ascii_digits(&self.int_digits(), false)
    }

    /// The comparison `value <op> n` with a Python `int`.
    pub fn cmp_int(&self, n: &BigInt) -> Ordering {
        match self.trunc().cmp(n) {
            Ordering::Equal if self.has_fraction() => Ordering::Greater,
            o => o,
        }
    }

    /// `value % 1`.
    ///
    /// # Errors
    ///
    /// `InvalidOperation: [<class 'decimal.DivisionImpossible'>]` if the integral part
    /// has more than 28 digits.
    pub fn rem_one(&self) -> PyResult<Decimal> {
        if self.int_digits().len() > PREC {
            return Err(PyError::new(
                Kind::InvalidOperation,
                "[<class 'decimal.DivisionImpossible'>]",
            ));
        }
        if self.exponent >= 0 {
            return Ok(Decimal {
                digits: Vec::new(),
                exponent: 0,
            });
        }
        let keep = (self.digits.len() as i64 + self.exponent).max(0) as usize;
        let frac = self.digits[keep..].to_vec();
        Ok(Self::finalize(frac, self.exponent))
    }

    /// `60 * value`.
    pub fn times_sixty(&self) -> Decimal {
        // Coefficient times 6, then a zero digit: the coefficient times 60.
        let mut product = Vec::with_capacity(self.digits.len() + 2);
        let mut carry = 0u8;
        for &digit in self.digits.iter().rev() {
            let v = digit * 6 + carry;
            product.push(v % 10);
            carry = v / 10;
        }
        if carry > 0 {
            product.push(carry);
        }
        product.reverse();
        product.push(0);
        Self::finalize(product, self.exponent)
    }

    /// `mpd_qfinalize` for the default context: round to 28 digits, then to `Etiny`.
    fn finalize(digits: Vec<u8>, exponent: i64) -> Decimal {
        let Decimal {
            mut digits,
            mut exponent,
        } = Self::normalized(digits, exponent);
        if digits.is_empty() {
            // A zero keeps its exponent, clamped to Etiny.
            return Decimal {
                digits,
                exponent: exponent.max(ETINY),
            };
        }
        if digits.len() > PREC {
            let drop = digits.len() - PREC;
            (digits, exponent) = Self::round_off(digits, exponent, drop);
        }
        let adjusted = exponent + digits.len() as i64 - 1;
        if adjusted < EMIN && exponent < ETINY {
            let drop = (ETINY - exponent) as usize;
            (digits, exponent) = Self::round_off(digits, exponent, drop);
        }
        Self::normalized(digits, exponent)
    }

    /// Drops `drop` low digits with `ROUND_HALF_EVEN`.
    fn round_off(digits: Vec<u8>, exponent: i64, drop: usize) -> (Vec<u8>, i64) {
        let exponent = exponent + drop as i64;
        if drop > digits.len() {
            return (Vec::new(), exponent);
        }
        let (kept, dropped) = digits.split_at(digits.len() - drop);
        let mut kept = kept.to_vec();
        let first = dropped.first().copied().unwrap_or(0);
        let rest_nonzero = dropped.iter().skip(1).any(|&d| d != 0);
        let last_odd = kept.last().is_some_and(|d| d % 2 == 1);
        let up = first > 5 || (first == 5 && (rest_nonzero || last_odd));
        if !up {
            return (kept, exponent);
        }
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, 1);
                break;
            }
            i -= 1;
            if kept[i] == 9 {
                kept[i] = 0;
            } else {
                kept[i] += 1;
                break;
            }
        }
        if kept.len() > PREC {
            kept.pop();
            return (kept, exponent + 1);
        }
        (kept, exponent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::from_token(s).unwrap_or(Decimal {
            digits: vec![],
            exponent: 0,
        })
    }

    #[test]
    fn a_rejected_token_keeps_the_cause_of_to_decimal() {
        let chain = |s: &str| {
            let e = Decimal::from_token(s).unwrap_err();
            let cause = e.cause.expect("a cause");
            (e.message, cause.kind.name(), cause.message)
        };
        assert_eq!(
            chain("inf"),
            (
                "Could not convert inf to decimal".to_owned(),
                "ValueError",
                "Converted decimal value is infinite or NaN".to_owned()
            )
        );
        assert_eq!(chain("NaN").2, "Converted decimal value is infinite or NaN");
        assert_eq!(
            chain("."),
            (
                "Could not convert . to decimal".to_owned(),
                "InvalidOperation",
                "[<class 'decimal.ConversionSyntax'>]".to_owned()
            )
        );
    }

    #[test]
    fn like_the_default_context() {
        // Decimal('0.999999999999999999999999999999') % 1 == Decimal('1.000000000000000000000000000')
        let r = d("0.999999999999999999999999999999").rem_one();
        assert_eq!(
            r.as_ref().map(|v| (v.digits.len(), v.exponent)),
            Ok((28, -27))
        );
        let sixty = r.map(|v| v.times_sixty().trunc());
        assert_eq!(sixty, Ok(BigInt::from(60)));
        assert_eq!(
            d(&"1".repeat(29)).rem_one().map_err(|e| e.message),
            Err("[<class 'decimal.DivisionImpossible'>]".to_owned())
        );
        assert!(d(&"1".repeat(28)).rem_one().is_ok());
        assert_eq!(d("1234567890123456789012345678.5").rem_one(), Ok(d("0.5")));
        assert_eq!(d("2.5").cmp_int(&BigInt::from(2)), Ordering::Greater);
        assert_eq!(d("2.000").cmp_int(&BigInt::from(2)), Ordering::Equal);
        assert!(!d("5.000").rem_one().is_ok_and(|v| v.is_nonzero()));
        let tiny = format!("0.{}1", "0".repeat(1_000_030));
        assert!(!d(&tiny).rem_one().is_ok_and(|v| v.is_nonzero()));
        assert_eq!(d("٣.٥").trunc(), BigInt::from(3));
        assert!(Decimal::from_token("nan").is_err());
        assert!(Decimal::from_token(".").is_err());
        // 60 * Decimal('0.0166666666666666666666666666666666666') rounds to 1.000...
        assert_eq!(
            d("0.0166666666666666666666666666666666666")
                .rem_one()
                .map(|v| v.times_sixty().trunc()),
            Ok(BigInt::from(1))
        );
    }
}
