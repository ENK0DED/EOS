//! Python's integers: floor division and remainder (`//`, `%`, `divmod`) on `i64` and
//! `i128`, and [`BigInt`], an integer without limit for the places where a Python `int`
//! of the reference can exceed 64 bits (`int()` of a string of digits, `int()` of a large
//! float, the sums of `timedelta(...)`).
//!
//! Python rounds the quotient down and gives the remainder the sign of the divisor. The
//! conversions to C types keep the messages of CPython 3.13 (`c_int`, `c_long`).

use std::cmp::Ordering;
use std::fmt;

use crate::error::{PyError, PyResult};

/// `a // b` for `b != 0`.
pub fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `a % b` for `b != 0`.
pub fn modulo(a: i64, b: i64) -> i64 {
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

/// `divmod(a, b)` for `b != 0`.
pub fn divmod(a: i64, b: i64) -> (i64, i64) {
    (floor_div(a, b), modulo(a, b))
}

/// `a // b` for `b != 0` on `i128`.
pub fn floor_div_128(a: i128, b: i128) -> i128 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `a % b` for `b != 0` on `i128`.
pub fn modulo_128(a: i128, b: i128) -> i128 {
    let r = a % b;
    if r != 0 && ((r < 0) != (b < 0)) {
        r + b
    } else {
        r
    }
}

/// Base of the limbs of [`BigInt`].
const BASE: u64 = 1_000_000_000;

/// Python's limit of digits for conversions between `int` and `str`
/// (`sys.get_int_max_str_digits()`, default 4300).
pub const MAX_STR_DIGITS: usize = 4300;

/// A Python `int` of any size: sign and magnitude in limbs of nine decimal digits.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct BigInt {
    negative: bool,
    /// Little-endian limbs below [`BASE`], no zero limb at the top; empty is zero.
    limbs: Vec<u32>,
}

impl BigInt {
    /// Zero.
    pub fn zero() -> Self {
        Self::default()
    }

    fn trim(mut self) -> Self {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        if self.limbs.is_empty() {
            self.negative = false;
        }
        self
    }

    /// The value of an `i128`.
    pub fn from_i128(v: i128) -> Self {
        let negative = v < 0;
        let mut m = v.unsigned_abs();
        let mut limbs = Vec::new();
        while m > 0 {
            limbs.push((m % u128::from(BASE)) as u32);
            m /= u128::from(BASE);
        }
        Self { negative, limbs }
    }

    /// The value as `i128`, `None` if it does not fit.
    pub fn to_i128(&self) -> Option<i128> {
        let mut m: u128 = 0;
        for &limb in self.limbs.iter().rev() {
            m = m
                .checked_mul(u128::from(BASE))?
                .checked_add(u128::from(limb))?;
        }
        if self.negative {
            if m == i128::MIN.unsigned_abs() {
                Some(i128::MIN)
            } else {
                i128::try_from(m).ok().map(|v| -v)
            }
        } else {
            i128::try_from(m).ok()
        }
    }

    /// The value as `i64`, `None` if it does not fit.
    pub fn to_i64(&self) -> Option<i64> {
        self.to_i128().and_then(|v| i64::try_from(v).ok())
    }

    /// The value of ASCII decimal digits (no sign, no underscores).
    pub fn from_ascii_digits(digits: &[u8], negative: bool) -> Self {
        let mut limbs = Vec::with_capacity(digits.len() / 9 + 1);
        let mut end = digits.len();
        while end > 0 {
            let start = end.saturating_sub(9);
            let mut limb: u32 = 0;
            for &d in &digits[start..end] {
                limb = limb * 10 + u32::from(d - b'0');
            }
            limbs.push(limb);
            end = start;
        }
        Self { negative, limbs }.trim()
    }

    /// `x < 0`.
    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// `x == 0`.
    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    /// `-x`.
    pub fn neg(&self) -> Self {
        Self {
            negative: !self.negative,
            limbs: self.limbs.clone(),
        }
        .trim()
    }

    /// `abs(x)`.
    pub fn abs(&self) -> Self {
        Self {
            negative: false,
            limbs: self.limbs.clone(),
        }
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
        a.len()
            .cmp(&b.len())
            .then_with(|| a.iter().rev().cmp(b.iter().rev()))
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
        let mut carry = 0u64;
        for i in 0..a.len().max(b.len()) {
            let s = u64::from(*a.get(i).unwrap_or(&0)) + u64::from(*b.get(i).unwrap_or(&0)) + carry;
            out.push((s % BASE) as u32);
            carry = s / BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    /// `a - b` for `|a| >= |b|`.
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0i64;
        for (i, &limb) in a.iter().enumerate() {
            let mut d = i64::from(limb) - i64::from(*b.get(i).unwrap_or(&0)) - borrow;
            borrow = 0;
            if d < 0 {
                d += BASE as i64;
                borrow = 1;
            }
            out.push(d as u32);
        }
        out
    }

    /// `self + other`.
    pub fn add(&self, other: &BigInt) -> BigInt {
        if self.negative == other.negative {
            return Self {
                negative: self.negative,
                limbs: Self::add_mag(&self.limbs, &other.limbs),
            }
            .trim();
        }
        match Self::cmp_mag(&self.limbs, &other.limbs) {
            Ordering::Less => Self {
                negative: other.negative,
                limbs: Self::sub_mag(&other.limbs, &self.limbs),
            }
            .trim(),
            _ => Self {
                negative: self.negative,
                limbs: Self::sub_mag(&self.limbs, &other.limbs),
            }
            .trim(),
        }
    }

    /// `self - other`.
    pub fn sub(&self, other: &BigInt) -> BigInt {
        self.add(&other.neg())
    }

    /// `self * other`.
    pub fn mul(&self, other: &BigInt) -> BigInt {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut acc = vec![0u64; self.limbs.len() + other.limbs.len() + 1];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in other.limbs.iter().enumerate() {
                let cur = acc[i + j] + u64::from(a) * u64::from(b) + carry;
                acc[i + j] = cur % BASE;
                carry = cur / BASE;
            }
            let mut k = i + other.limbs.len();
            while carry > 0 {
                let cur = acc[k] + carry;
                acc[k] = cur % BASE;
                carry = cur / BASE;
                k += 1;
            }
        }
        Self {
            negative: self.negative != other.negative,
            limbs: acc.into_iter().map(|v| v as u32).collect(),
        }
        .trim()
    }

    /// `self * k`.
    pub fn mul_i64(&self, k: i64) -> BigInt {
        self.mul(&BigInt::from(k))
    }

    /// Magnitude divided by a positive divisor: quotient and remainder (truncated).
    fn divrem_small(&self, d: u64) -> (Vec<u32>, u64) {
        let mut q = vec![0u32; self.limbs.len()];
        let mut rem = 0u128;
        let d = u128::from(d);
        for i in (0..self.limbs.len()).rev() {
            // rem < d <= 2**63, so cur < d * BASE and the quotient limb is below BASE.
            let cur = rem * u128::from(BASE) + u128::from(self.limbs[i]);
            q[i] = (cur / d) as u32;
            rem = cur % d;
        }
        (q, rem as u64)
    }

    /// `divmod(self, d)` with Python's floor semantics, for any `d` but zero.
    ///
    /// # Panics
    ///
    /// For a zero divisor; callers check it first (`ZeroDivisionError`).
    pub fn divmod_i64(&self, d: i64) -> (BigInt, i64) {
        let divisor = d.unsigned_abs();
        let (q, r) = self.divrem_small(divisor);
        let mut quotient = Self {
            negative: self.negative != (d < 0),
            limbs: q,
        }
        .trim();
        // Truncated remainder has the sign of the dividend.
        let mut rem = if self.negative { -(r as i64) } else { r as i64 };
        if rem != 0 && ((rem < 0) != (d < 0)) {
            rem += d;
            quotient = quotient.sub(&BigInt::from(1));
        }
        (quotient, rem)
    }

    /// Number of decimal digits of the magnitude (1 for zero).
    pub fn digit_count(&self) -> usize {
        match self.limbs.last() {
            None => 1,
            Some(&top) => (self.limbs.len() - 1) * 9 + top.to_string().len(),
        }
    }

    /// The exact value of the integral part of a finite float (`int(x)`).
    ///
    /// # Errors
    ///
    /// `ValueError` for NaN and `OverflowError` for infinities, as `int(x)` raises them.
    pub fn from_f64(x: f64) -> PyResult<BigInt> {
        if x.is_nan() {
            return Err(PyError::value("cannot convert float NaN to integer"));
        }
        if x.is_infinite() {
            return Err(PyError::overflow(
                "cannot convert float infinity to integer",
            ));
        }
        let t = x.trunc();
        if t.abs() < 9.0e15 {
            return Ok(BigInt::from(t as i64));
        }
        let bits = t.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i64 - 1075;
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let mut value = BigInt::from(mantissa as i64);
        let mut e = exponent;
        while e >= 29 {
            value = value.mul_i64(1 << 29);
            e -= 29;
        }
        if e > 0 {
            value = value.mul_i64(1 << e);
        }
        if e < 0 {
            // Only for |t| < 2**53, handled above.
            value = value.divmod_i64(1 << (-e)).0;
        }
        Ok(if t < 0.0 { value.neg() } else { value })
    }

    /// `float(self)`, correctly rounded.
    ///
    /// # Errors
    ///
    /// `OverflowError: int too large to convert to float`.
    pub fn to_f64(&self) -> PyResult<f64> {
        let v: f64 = self.to_string().parse().unwrap_or(f64::INFINITY);
        if v.is_infinite() {
            return Err(PyError::overflow("int too large to convert to float"));
        }
        Ok(v)
    }

    /// `str(self)` with Python's limit of 4300 digits.
    ///
    /// # Errors
    ///
    /// `ValueError` for more digits, as `str(int)` raises it.
    pub fn to_str_checked(&self) -> PyResult<String> {
        if self.digit_count() > MAX_STR_DIGITS {
            return Err(PyError::value(format!(
                "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion; \
                 use sys.set_int_max_str_digits() to increase the limit"
            )));
        }
        Ok(self.to_string())
    }

    /// Exact comparison with a float (`int < float` and so on); `None` for NaN.
    pub fn cmp_f64(&self, x: f64) -> Option<Ordering> {
        if x.is_nan() {
            return None;
        }
        if x.is_infinite() {
            return Some(if x > 0.0 {
                Ordering::Less
            } else {
                Ordering::Greater
            });
        }
        let Ok(int) = BigInt::from_f64(x) else {
            return None;
        };
        match self.cmp(&int) {
            Ordering::Equal => {
                let frac = x - x.trunc();
                Some(if frac > 0.0 {
                    Ordering::Less
                } else if frac < 0.0 {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                })
            }
            o => Some(o),
        }
    }
}

impl From<i64> for BigInt {
    fn from(v: i64) -> Self {
        Self::from_i128(i128::from(v))
    }
}

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => Self::cmp_mag(&self.limbs, &other.limbs),
            (true, true) => Self::cmp_mag(&other.limbs, &self.limbs),
        }
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((top, rest)) = self.limbs.split_last() else {
            return f.write_str("0");
        };
        let mut s = String::with_capacity(self.limbs.len() * 9 + 1);
        if self.negative {
            s.push('-');
        }
        s.push_str(&top.to_string());
        for limb in rest.iter().rev() {
            s.push_str(&format!("{limb:09}"));
        }
        f.write_str(&s)
    }
}

/// `PyLong_AsInt` (Argument Clinic `int`): the value as C `int`.
///
/// # Errors
///
/// `OverflowError: Python int too large to convert to C int` for every value outside the
/// range, large or small.
pub fn c_int(v: &BigInt) -> PyResult<i32> {
    v.to_i64()
        .and_then(|x| i32::try_from(x).ok())
        .ok_or_else(|| PyError::overflow("Python int too large to convert to C int"))
}

/// `PyLong_AsLong`: the value as C `long` (64 bits on the reference platform).
///
/// # Errors
///
/// `OverflowError: Python int too large to convert to C long`.
pub fn c_long(v: &BigInt) -> PyResult<i64> {
    v.to_i64()
        .ok_or_else(|| PyError::overflow("Python int too large to convert to C long"))
}

/// `PyArg_ParseTuple` format `"i"`: C `int` with the messages of the `datetime`
/// constructors ("signed integer is greater than maximum" / "less than minimum", and
/// `PyLong_AsLong`'s message beyond 64 bits).
///
/// # Errors
///
/// `OverflowError` as described.
pub fn arg_int(v: &BigInt) -> PyResult<i32> {
    let long = c_long(v)?;
    if long > i64::from(i32::MAX) {
        return Err(PyError::overflow("signed integer is greater than maximum"));
    }
    if long < i64::from(i32::MIN) {
        return Err(PyError::overflow("signed integer is less than minimum"));
    }
    Ok(long as i32)
}

/// Exact comparison of a Python `int` (`i64`) with a float; `None` for NaN.
pub fn cmp_i64_f64(a: i64, x: f64) -> Option<Ordering> {
    BigInt::from(a).cmp_f64(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_python() {
        assert_eq!(divmod(-7, 2), (-4, 1));
        assert_eq!(divmod(7, -2), (-4, -1));
        assert_eq!(divmod(-7, -2), (3, -1));
        assert_eq!(divmod(6, 3), (2, 0));
        assert_eq!(floor_div_128(-1, 1_000_000), -1);
        assert_eq!(modulo_128(-1, 1_000_000), 999_999);
    }

    #[test]
    fn big_integers() {
        let a = BigInt::from_ascii_digits(b"170141183460469231731687303715884105728", true);
        assert_eq!(a.to_i128(), Some(i128::MIN));
        assert_eq!(a.to_string(), "-170141183460469231731687303715884105728");
        assert_eq!(a.add(&BigInt::from(1)).to_i128(), Some(i128::MIN + 1));
        let b = BigInt::from_ascii_digits(&[b'9'; 100], false);
        assert_eq!(b.digit_count(), 100);
        assert_eq!(b.add(&BigInt::from(1)).digit_count(), 101);
        assert_eq!(b.sub(&b), BigInt::zero());
        assert_eq!(BigInt::from(-7).divmod_i64(2), (BigInt::from(-4), 1));
        assert_eq!(BigInt::from(7).divmod_i64(-2), (BigInt::from(-4), -1));
        let x = BigInt::from_f64(f64::from_bits(0x4630_0000_0000_0000)).unwrap_or_default();
        assert_eq!(x.to_string(), "1267650600228229401496703205376");
        assert_eq!(BigInt::from_f64(-1.5e300).map(|v| v.digit_count()), Ok(301));
        assert_eq!(x.mul(&x.neg()).to_string().len(), 62);
        assert_eq!(BigInt::from(3).cmp_f64(3.5), Some(Ordering::Less));
        assert_eq!(BigInt::from(-3).cmp_f64(-3.5), Some(Ordering::Greater));
        assert!(c_int(&BigInt::from(1 << 40)).is_err());
        assert_eq!(
            arg_int(&BigInt::from(-(1 << 40))).map_err(|e| e.message),
            Err("signed integer is less than minimum".to_owned())
        );
        assert_eq!(
            c_long(&b).map_err(|e| e.message),
            Err("Python int too large to convert to C long".to_owned())
        );
    }
}
