//! Scalar operations as Python and numba compiled code compute them.
//!
//! Every function is replayed against golden cases in `tests/golden_py.rs`.

use std::fmt;

/// A division by zero, the `ZeroDivisionError` of Python.
///
/// Python floats, Python ints and numba compiled code raise it for `/`, `//` and `%` with
/// a divisor of 0. numpy arrays and numpy scalars do not: they return infinity or NaN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroDivisionError;

impl ZeroDivisionError {
    /// The name of the Python exception, as golden cases record it.
    pub const NAME: &'static str = "ZeroDivisionError";
}

impl fmt::Display for ZeroDivisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("division by zero")
    }
}

impl std::error::Error for ZeroDivisionError {}

/// Returns `min(a, b)` of Python and numba: `b` only if it is less than `a`.
///
/// With a NaN the result is `a`, whichever of the two the NaN is, and of two zeros it is
/// `a`. So the order of the arguments must be the order in the Python source.
#[must_use]
pub fn min<T: PartialOrd + Copy>(a: T, b: T) -> T {
    if b < a { b } else { a }
}

/// Returns `max(a, b)` of Python and numba: `b` only if it is greater than `a`.
///
/// With a NaN the result is `a`, whichever of the two the NaN is, and of two zeros it is
/// `a`. So the order of the arguments must be the order in the Python source.
#[must_use]
pub fn max<T: PartialOrd + Copy>(a: T, b: T) -> T {
    if b > a { b } else { a }
}

/// Returns `a / b` of Python floats and numba compiled code.
///
/// Use it where the divisor can be 0. Where the Python code rules that out right before
/// the division (`x / y if y > 0 else ...`), the plain `/` is the same.
///
/// # Errors
///
/// If `b` is 0 (of either sign), where Python raises.
pub fn true_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError)
    } else {
        Ok(a / b)
    }
}

/// Returns quotient and remainder of Python's float `divmod`.
fn float_div_mod(a: f64, b: f64) -> (f64, f64) {
    // The algorithm of CPython (float_divmod) that numba also compiles.
    let mut remainder = a % b;
    let mut quotient = (a - remainder) / b;
    if remainder != 0.0 {
        // The remainder takes the sign of the divisor.
        if (b < 0.0) != (remainder < 0.0) {
            remainder += b;
            quotient -= 1.0;
        }
    } else {
        remainder = 0.0_f64.copysign(b);
    }
    let floored = if quotient != 0.0 {
        let floored = quotient.floor();
        if quotient - floored > 0.5 {
            floored + 1.0
        } else {
            floored
        }
    } else {
        0.0_f64.copysign(a / b)
    };
    (floored, remainder)
}

/// Returns `a // b` of Python floats and numba compiled code: rounded towards minus
/// infinity.
///
/// # Errors
///
/// If `b` is 0, where Python raises.
pub fn floor_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError)
    } else {
        Ok(float_div_mod(a, b).0)
    }
}

/// Returns `a % b` of Python floats and numba compiled code: with the sign of `b`.
///
/// # Errors
///
/// If `b` is 0, where Python raises.
pub fn modulo(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError)
    } else {
        Ok(float_div_mod(a, b).1)
    }
}

/// Returns `a // b` of Python ints and numba compiled code: rounded towards minus
/// infinity, where Rust's `/` rounds towards zero.
///
/// `i64::MIN // -1` wraps to `i64::MIN`; a Python int would grow instead.
///
/// # Errors
///
/// If `b` is 0, where Python raises.
pub fn floor_div_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError);
    }
    let quotient = a.wrapping_div(b);
    let remainder = a.wrapping_rem(b);
    Ok(if remainder != 0 && (remainder < 0) != (b < 0) {
        quotient - 1
    } else {
        quotient
    })
}

/// Returns `a % b` of Python ints and numba compiled code: with the sign of `b`, where
/// Rust's `%` has the sign of `a`.
///
/// # Errors
///
/// If `b` is 0, where Python raises.
pub fn modulo_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError);
    }
    let remainder = a.wrapping_rem(b);
    Ok(if remainder != 0 && (remainder < 0) != (b < 0) {
        remainder + b
    } else {
        remainder
    })
}

/// 2^63 as a float: the first value above the 64 bit ints.
const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;

/// Returns whether the integer part of `x` fits a 64 bit int.
fn fits_i64(x: f64) -> bool {
    (-TWO_POW_63..TWO_POW_63).contains(&x)
}

/// Returns `int(x)` of a Python float: truncated towards zero.
///
/// `None` for NaN and infinities, where Python raises, and for values outside 64 bits,
/// where Python returns a larger int.
#[must_use]
pub fn int(x: f64) -> Option<i64> {
    #[allow(clippy::cast_possible_truncation)]
    fits_i64(x).then_some(x as i64)
}

/// Returns `int(x)` of a float in numba compiled code on x86-64: truncated towards zero.
///
/// For NaN, infinities and values outside 64 bits compiled code does not raise. It returns
/// what the processor returns, on x86-64 `i64::MIN`. Rust's `as` would give 0 or the
/// nearest int.
#[must_use]
pub fn njit_int(x: f64) -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    if fits_i64(x) { x as i64 } else { i64::MIN }
}

/// Returns `round(x)` of a Python float: the nearest int, halves to the even neighbour.
///
/// `None` where [`int`] is `None`.
#[must_use]
pub fn round(x: f64) -> Option<i64> {
    int(x.round_ties_even())
}

/// Returns `round(x, ndigits)` of a Python float for `ndigits >= 0`.
///
/// Python rounds the exact decimal expansion of the float to `ndigits` decimals (halves to
/// even) and returns the float nearest to that decimal. That is not
/// `(x * 10^n).round() / 10^n`.
#[must_use]
pub fn round_digits(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    // Rust formats the exact value correctly rounded, halves to even, like Python's dtoa.
    format!("{x:.ndigits$}")
        .parse()
        .expect("a formatted float is a float")
}

/// Returns the builtin `sum(values)` of Python floats (Python 3.12 and later).
///
/// Python does not add floats from left to right: it keeps the rounding errors in a
/// correction term and adds it at the end (Neumaier's summation), so `sum([0.1] * 10)` is
/// `1.0`. This holds for `float` items only. The elements of a numpy array are numpy
/// scalars, which Python adds from left to right: use [`crate::njit::sum`] for those.
///
/// An empty sum is the int `0` in Python and `0.0` here.
#[must_use]
pub fn sum(values: &[f64]) -> f64 {
    // The start value is the int 0, and 0 + x of the first item is a plain addition.
    let mut sum = 0.0;
    let mut correction = 0.0;
    for &x in values {
        let next = sum + x;
        if sum.abs() >= x.abs() {
            correction += (sum - next) + x;
        } else {
            correction += (x - next) + sum;
        }
        sum = next;
    }
    // As in CPython: no correction that is not finite, it would turn an infinite sum into
    // NaN. (The test for 0 only matters for a start value of -0.0, which is not offered.)
    if correction != 0.0 && correction.is_finite() {
        sum += correction;
    }
    sum
}

/// Returns `x ** y` of Python floats: `pow()` of the C library.
///
/// Use it also for the exponents 2 and 0.5. The C library's `pow(x, 2.0)` is not `x * x`
/// for about one value in 1000, and neither is `pow(x, 0.5)` the square root. Rust's
/// `powf` with a constant exponent is no substitute: the optimizer replaces `powf(2.0)` by
/// `x * x` and `powf(0.5)` by `sqrt`, so a release build gives other bits than a debug
/// build. This function hides the exponent from the optimizer.
///
/// For numpy arrays `x ** 2` is `x * x` and `x ** 0.5` is `sqrt(x)`; write those.
///
/// Only for arguments where Python returns a float: Python raises for `0.0` with a
/// negative exponent and on overflow, and returns a complex number for a negative base
/// with a fractional exponent.
#[must_use]
#[inline(never)]
pub fn pow(x: f64, y: f64) -> f64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that may call powf"
    )]
    std::hint::black_box(x).powf(std::hint::black_box(y))
}
