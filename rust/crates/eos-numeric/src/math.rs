//! The functions of Python's `math` module, with their exceptions.
//!
//! CPython calls the math library of the platform and then turns some results into
//! exceptions: `math.log(0.0)` raises where the C function returns minus infinity. In
//! numba compiled code the same call does not raise: it returns the NaN or infinity of the
//! C function, which is what Rust's `f64` methods return. So use these functions for
//! `math.<f>` outside of compiled code and the `f64` methods (`x.exp()`, `x.ln()`, ...,
//! and [`crate::py::pow`]) for compiled code.
//!
//! The values are those of the math library of the platform: `tests/golden_libm.rs`
//! replays them and the exceptions against the reference.

use std::fmt;

use crate::PyException;

/// An exception of a function of Python's `math` module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathError {
    /// `ValueError: math domain error`: the function has no value there (`log(-1.0)`) or
    /// has a pole (`log(0.0)`).
    Domain,
    /// `OverflowError: math range error`: the value is larger than the largest float.
    Range,
}

impl fmt::Display for MathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Domain => "math domain error",
            Self::Range => "math range error",
        })
    }
}

impl std::error::Error for MathError {}

impl PyException for MathError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Domain => "ValueError",
            Self::Range => "OverflowError",
        }
    }
}

/// Applies CPython's check of a function of one argument (`math_1`): a NaN from a number
/// is a domain error; an infinity from a finite number is a range error if the function
/// can overflow, else a domain error.
fn checked(x: f64, result: f64, can_overflow: bool) -> Result<f64, MathError> {
    if result.is_nan() && !x.is_nan() {
        return Err(MathError::Domain);
    }
    if result.is_infinite() && x.is_finite() {
        return Err(if can_overflow {
            MathError::Range
        } else {
            MathError::Domain
        });
    }
    Ok(result)
}

/// Returns `math.exp(x)`.
///
/// # Errors
///
/// [`MathError::Range`] if the result overflows.
pub fn exp(x: f64) -> Result<f64, MathError> {
    checked(x, x.exp(), true)
}

/// Returns `math.log(x)`, the natural logarithm.
///
/// # Errors
///
/// [`MathError::Domain`] for 0 and for negative values.
pub fn log(x: f64) -> Result<f64, MathError> {
    checked(x, x.ln(), false)
}

/// Returns `math.sqrt(x)`.
///
/// # Errors
///
/// [`MathError::Domain`] for negative values.
pub fn sqrt(x: f64) -> Result<f64, MathError> {
    checked(x, x.sqrt(), false)
}

/// Returns `math.sin(x)`.
///
/// # Errors
///
/// [`MathError::Domain`] for infinities.
pub fn sin(x: f64) -> Result<f64, MathError> {
    checked(x, x.sin(), false)
}

/// Returns `math.cos(x)`.
///
/// # Errors
///
/// [`MathError::Domain`] for infinities.
pub fn cos(x: f64) -> Result<f64, MathError> {
    checked(x, x.cos(), false)
}

/// Returns `math.tanh(x)`. It has a value for every argument.
///
/// # Errors
///
/// None on this platform; the signature is that of the other functions.
pub fn tanh(x: f64) -> Result<f64, MathError> {
    checked(x, x.tanh(), false)
}

/// Returns `math.pow(x, y)`.
///
/// It is not `x ** y` of Python floats ([`crate::py::pow_checked`]): the exceptions
/// differ, and `math.pow` never returns a complex number.
///
/// # Errors
///
/// [`MathError::Domain`] for a negative base with an exponent that is not whole and for a
/// base of 0 with a negative exponent, [`MathError::Range`] if the result overflows.
pub fn pow(x: f64, y: f64) -> Result<f64, MathError> {
    if !x.is_finite() || !y.is_finite() {
        // CPython decides these itself; none of them is an error.
        return Ok(if x.is_nan() {
            if y == 0.0 { 1.0 } else { x }
        } else if y.is_nan() {
            if x == 1.0 { 1.0 } else { y }
        } else if x.is_infinite() {
            let odd = y.is_finite() && y.abs() % 2.0 == 1.0;
            if y > 0.0 {
                if odd { x } else { x.abs() }
            } else if y == 0.0 {
                1.0
            } else if odd {
                0.0_f64.copysign(x)
            } else {
                0.0
            }
        } else if x.abs() == 1.0 {
            1.0
        } else if (y > 0.0 && x.abs() > 1.0) || (y < 0.0 && x.abs() < 1.0) {
            f64::INFINITY
        } else {
            0.0
        });
    }
    let result = crate::py::pow(x, y);
    if result.is_nan() {
        return Err(MathError::Domain);
    }
    if result.is_infinite() {
        return Err(if x == 0.0 {
            MathError::Domain
        } else {
            MathError::Range
        });
    }
    Ok(result)
}
