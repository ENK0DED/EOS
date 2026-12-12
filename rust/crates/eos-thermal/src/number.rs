//! A number as the reference receives it where an argument may be a Python `int` or a
//! `float`, and the int takes part in exact int arithmetic before Python converts it.

use std::cmp::Ordering;

use eos_pydantic::value::{Int, Value, py_compare};
use num_bigint::Sign;

use crate::error::{Error, Result};

/// A Python `int` (a `bool` as 0 or 1) or `float`.
#[derive(Debug, Clone, PartialEq)]
pub enum Number {
    /// An `int` of any size.
    Int(Int),
    /// A `float`.
    Float(f64),
}

impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<i64> for Number {
    fn from(value: i64) -> Self {
        Self::Int(Int::Small(value))
    }
}

impl Number {
    /// `float(number)`, correctly rounded.
    ///
    /// # Errors
    ///
    /// `OverflowError("int too large to convert to float")` for an int whose float is
    /// infinite, as `math.isfinite` and int-float arithmetic raise it.
    pub fn to_f64(&self) -> Result<f64> {
        match self {
            Self::Float(float) => Ok(*float),
            Self::Int(int) => int.to_f64().ok_or_else(int_too_large),
        }
    }

    /// `number > 0`, exact for an int.
    pub(crate) fn is_positive(&self) -> bool {
        match self {
            Self::Float(float) => *float > 0.0,
            Self::Int(Int::Small(int)) => *int > 0,
            Self::Int(int @ Int::Big(_)) => int.to_big().sign() == Sign::Plus,
        }
    }

    /// The number as a Python value.
    fn value(&self) -> Value {
        match self {
            Self::Int(int) => Value::Int(int.clone()),
            Self::Float(float) => Value::Float(*float),
        }
    }

    /// Python's comparison of the number with another: exact between an int and a float,
    /// `None` where one is NaN.
    pub(crate) fn compare(&self, other: &Self) -> Option<Ordering> {
        py_compare(&self.value(), &other.value()).ok().flatten()
    }

    /// Python's comparison of the number with a float.
    pub(crate) fn compare_f64(&self, other: f64) -> Option<Ordering> {
        self.compare(&Self::Float(other))
    }

    /// `-number`, exact for an int.
    pub(crate) fn neg(&self) -> Self {
        match self {
            Self::Int(int) => Self::Int(Int::from_big(-int.to_big())),
            Self::Float(float) => Self::Float(-float),
        }
    }

    /// `number + other`: exact for two ints, a float sum where either is a float.
    ///
    /// # Errors
    ///
    /// `OverflowError` for an int beyond the float range added to a float.
    pub(crate) fn add(&self, other: &Self) -> Result<Self> {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => Ok(Self::Int(Int::from_big(a.to_big() + b.to_big()))),
            _ => Ok(Self::Float(self.to_f64()? + other.to_f64()?)),
        }
    }

    /// `number * factor / divisor`: an int is multiplied exactly and the product rounded
    /// once to a float, as Python divides an int by a float.
    ///
    /// # Errors
    ///
    /// `OverflowError` for a product beyond the float range.
    pub(crate) fn times_over(&self, factor: i64, divisor: f64) -> Result<f64> {
        match self {
            #[allow(clippy::cast_precision_loss, reason = "a small factor, exact in f64")]
            Self::Float(float) => Ok(*float * factor as f64 / divisor),
            Self::Int(int) => {
                let product = Int::from_big(int.to_big() * factor);
                Ok(product.to_f64().ok_or_else(int_too_large)? / divisor)
            }
        }
    }
}

/// A Python int as a lease or a count in seconds, steps or hours: the int itself within
/// 64 bits, `i64::MAX` above and `i64::MIN` below.
///
/// The thermal functions compare such an int only with differences of timestamps or
/// with a count of events, and multiply hours by 3600 in 128 bits: no difference of two
/// timestamps exceeds about 3.2e11 s (year 1 to 9999), far below `i64::MAX`, so a
/// saturated int compares as the int itself and the result cannot differ. Negative
/// ints stay negative, so every check for a positive value refuses them as Python does.
#[must_use]
pub fn saturating_i64(int: &Int) -> i64 {
    match int {
        Int::Small(small) => *small,
        Int::Big(big) => {
            if big.sign() == Sign::Minus {
                i64::MIN
            } else {
                i64::MAX
            }
        }
    }
}

/// The `OverflowError` of `float(int)` beyond the float range.
fn int_too_large() -> Error {
    Error::Other {
        class: "OverflowError",
        message: "int too large to convert to float".to_owned(),
    }
}
