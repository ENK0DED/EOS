//! What numba 0.68 compiled code computes differently from Python and numpy.
//!
//! Inside a function compiled with `njit`:
//!
//! - `/`, `//` and `%` raise `ZeroDivisionError` like Python, but with other messages, and
//!   `//` and `%` of ints return 0 where the Python int would outgrow 64 bits.
//! - `round()`, `math.floor()` and `math.ceil()` return 64 bit ints without raising, and
//!   `round(x, ndigits)` scales by a power of ten instead of rounding the decimal value.
//! - `/` of ints divides the two ints as floats, where Python divides them exactly.
//! - `**` with an int exponent is a chain of products, not `pow()`, and so are the float
//!   constants `2.0` and `0.5` as exponents (a product and a square root).
//! - The methods of a numpy array are numba's own loops, not numpy's. Their results
//!   differ from numpy's in the last bits (`sum`) and in the sign of a zero (`max`, `min`),
//!   and `np.clip` skips a NaN bound.
//!
//! Use these functions for code that is compiled in the reference, and [`crate::py`] and
//! [`crate::np`] for code that is not. `min(a, b)` and `max(a, b)` of compiled code are
//! [`crate::py::min`] and [`crate::py::max`], the result of `**` with a float exponent in
//! a variable is [`crate::py::pow`], and a stable `np.argsort` and `np.searchsorted` in
//! compiled code are those of [`crate::np`].
//!
//! Every function is replayed against golden cases in `tests/golden_njit.rs`.

use crate::py::{self, ZeroDivisionError};

/// Returns `a / b` of floats in compiled code.
///
/// Use it where the divisor can be 0. Where the Python code rules that out right before
/// the division, the plain `/` is the same.
///
/// # Errors
///
/// If `b` is 0 (of either sign), where compiled code raises `division by zero`.
pub fn true_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::Division)
    } else {
        Ok(a / b)
    }
}

/// Returns `a / b` of ints in compiled code: the division of the two ints as floats.
///
/// Python divides the ints exactly ([`crate::py::true_div_int`]); the two differ for ints
/// above 2^53.
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `division by zero`.
pub fn true_div_int(a: i64, b: i64) -> Result<f64, ZeroDivisionError> {
    #[allow(clippy::cast_precision_loss)]
    true_div(a as f64, b as f64)
}

/// Returns `a // b` of floats in compiled code: rounded towards minus infinity.
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `division by zero`.
pub fn floor_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::Division)
    } else {
        Ok(py::float_div_mod(a, b).0)
    }
}

/// Returns `a % b` of floats in compiled code: with the sign of `b`.
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `modulo by zero`.
pub fn modulo(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::Modulo)
    } else {
        Ok(py::float_div_mod(a, b).1)
    }
}

/// Returns `a // b` of ints in compiled code: rounded towards minus infinity.
///
/// `i64::MIN // -1` is 0: the quotient 2^63 does not fit, and numba returns 0 instead of
/// wrapping. (A Python int grows, see [`crate::py::floor_div_int`].)
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `integer division by zero`.
pub fn floor_div_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError::IntegerDivision);
    }
    if a == i64::MIN && b == -1 {
        return Ok(0);
    }
    Ok(py::int_div_mod(a, b).0)
}

/// Returns `a % b` of ints in compiled code: with the sign of `b`.
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `integer modulo by zero`.
pub fn modulo_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError::IntegerModulo);
    }
    if a == i64::MIN && b == -1 {
        return Ok(0);
    }
    Ok(py::int_div_mod(a, b).1)
}

/// Returns `int(x)` of a float in compiled code on x86-64, see [`crate::py::njit_int`].
#[must_use]
pub fn int(x: f64) -> i64 {
    py::njit_int(x)
}

/// Returns `round(x)` of a float in compiled code on x86-64: the nearest int, halves to
/// the even neighbour.
///
/// For NaN, infinities and values outside 64 bits compiled code does not raise: it returns
/// what the processor returns, `i64::MIN`.
#[must_use]
pub fn round(x: f64) -> i64 {
    py::njit_int(x.round_ties_even())
}

/// Returns `math.floor(x)` of a float in compiled code on x86-64: a 64 bit int.
///
/// For NaN, infinities and values outside 64 bits it is `i64::MIN`, where Python raises
/// or returns a larger int ([`crate::py::floor`]).
#[must_use]
pub fn floor(x: f64) -> i64 {
    py::njit_int(x.floor())
}

/// Returns `math.ceil(x)` of a float in compiled code on x86-64: a 64 bit int.
///
/// For NaN, infinities and values outside 64 bits it is `i64::MIN`, where Python raises
/// or returns a larger int ([`crate::py::ceil`]).
#[must_use]
pub fn ceil(x: f64) -> i64 {
    py::njit_int(x.ceil())
}

/// The largest int exponent that compiled code computes by products.
const POW_INT_MAX: i64 = 0x10000;

/// Returns `x ** n` of a float and an int exponent in compiled code.
///
/// numba does not call `pow()` for an int exponent: it multiplies by squaring (`x ** 2` is
/// `x * x`, `x ** 3` is `x * (x * x)`), and for a negative exponent divides `1.0` by that
/// product. This holds for an exponent in a variable and for a constant one. Above an
/// exponent of 65536 it is `pow()`. With a float exponent it is `pow()` too
/// ([`crate::py::pow`]), unless the compiler knows the exponent ([`pow_const`]).
///
/// # Errors
///
/// For a negative exponent if the product is 0 (a base of 0, or one that underflows),
/// where the division of compiled code raises `division by zero`.
///
/// # Panics
///
/// For the exponent `i64::MIN`, where compiled code raises `OverflowError`.
pub fn pow_int(x: f64, n: i64) -> Result<f64, ZeroDivisionError> {
    let invert = n < 0;
    let mut exponent = n.checked_abs().expect("the exponent i64::MIN");
    if exponent > POW_INT_MAX {
        #[allow(clippy::cast_precision_loss)]
        return Ok(py::pow(x, n as f64));
    }
    let mut result = 1.0;
    let mut square = x;
    while exponent != 0 {
        if exponent & 1 == 1 {
            result *= square;
        }
        exponent >>= 1;
        square *= square;
    }
    if invert {
        true_div(1.0, result)
    } else {
        Ok(result)
    }
}

/// Returns `x ** y` of compiled code for a float exponent that the compiler knows: a
/// constant in the source (`x ** 0.5`), or one that it can derive (a module constant).
///
/// `**` with a float exponent is `pow()`, but the compiler replaces the call for two
/// exponents: `x ** 2.0` is `x * x`, and `x ** 0.5` is the square root (with `pow`'s
/// results for minus infinity and `-0.0`). Both differ from `pow()` in the last bit for
/// some bases. Every other exponent, and every exponent in a variable that the compiler
/// cannot see through, is [`crate::py::pow`].
///
/// Whether the compiler knows an exponent that is not written at the `**` is not visible
/// in the Python source: record a golden case of such a function.
#[must_use]
pub fn pow_const(x: f64, y: f64) -> f64 {
    if y == 2.0 {
        x * x
    } else if y == 0.5 {
        if x == f64::NEG_INFINITY {
            f64::INFINITY
        } else {
            x.sqrt().abs()
        }
    } else {
        py::pow(x, y)
    }
}

/// Returns `round(x, ndigits)` of a float in compiled code.
///
/// numba scales by a power of ten, rounds to the nearest int (halves to even) and scales
/// back. Python rounds the exact decimal value ([`crate::py::round_ndigits`]), so the two
/// differ where the scaled value is not exact: `round(2.675, 2)` is `2.68` here and `2.67`
/// in Python.
#[must_use]
pub fn round_digits(x: f64, ndigits: i64) -> f64 {
    // The powers of ten are `10.0 ** n` of compiled code: products, not pow().
    let power_of_ten = |n: i64| pow_int(10.0, n).expect("a positive exponent does not divide");
    if !x.is_finite() {
        return x;
    }
    if ndigits >= 0 {
        // Two factors, because 10^ndigits can overflow where x * 10^ndigits does not.
        let (pow1, pow2) = if ndigits > 22 {
            (power_of_ten(ndigits - 22), 1e22)
        } else {
            (power_of_ten(ndigits), 1.0)
        };
        let scaled = (x * pow1) * pow2;
        if scaled.is_infinite() {
            return x;
        }
        (scaled.round_ties_even() / pow2) / pow1
    } else {
        let pow1 = power_of_ten(ndigits.checked_neg().expect("the digit count i64::MIN"));
        (x / pow1).round_ties_even() * pow1
    }
}

/// Returns `np.clip(x, low, high)` with scalar bounds for one element in compiled code:
/// `min(max(x, low), high)` of compiled code.
///
/// A NaN bound is skipped, where numpy returns NaN ([`crate::np::clip`]). A zero keeps its
/// sign against a bound that is the other zero, and with `low > high` the result is
/// `high`.
#[must_use]
pub fn clip(x: f64, low: f64, high: f64) -> f64 {
    py::min(py::max(x, low), high)
}

/// Returns `values.sum()` or `np.sum(values)` of compiled code: the sum from left to
/// right, starting at `0.0`.
///
/// numpy outside of compiled code adds in pairs of blocks, see [`crate::np::sum`]. The
/// builtin `sum()` over the elements of a numpy array outside of compiled code is this sum
/// too. An iterator's `sum()` is not: Rust starts at `-0.0`, so the sum of `[-0.0]` and of
/// nothing differs.
#[must_use]
pub fn sum(values: &[f64]) -> f64 {
    let mut sum = 0.0;
    for &value in values {
        sum += value;
    }
    sum
}

/// Returns `values.max()` of compiled code: NaN if a value is NaN, else the first of the
/// largest values (of two zeros of different sign the first).
///
/// `None` for no values, where numba raises `ValueError`.
#[must_use]
pub fn max(values: &[f64]) -> Option<f64> {
    extreme(values, |value, best| value > best)
}

/// Returns `values.min()` of compiled code: NaN if a value is NaN, else the first of the
/// smallest values (of two zeros of different sign the first).
///
/// `None` for no values, where numba raises `ValueError`.
#[must_use]
pub fn min(values: &[f64]) -> Option<f64> {
    extreme(values, |value, best| value < best)
}

/// Returns the first value no other value beats, or the first NaN.
fn extreme(values: &[f64], beats: impl Fn(f64, f64) -> bool) -> Option<f64> {
    let (&first, rest) = values.split_first()?;
    let mut best = first;
    if best.is_nan() {
        return Some(best);
    }
    for &value in rest {
        if value.is_nan() {
            return Some(value);
        }
        if beats(value, best) {
            best = value;
        }
    }
    Some(best)
}
