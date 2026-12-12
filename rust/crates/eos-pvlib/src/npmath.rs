//! numpy element operations that pvlib uses and that differ from the obvious Rust form.
//!
//! The trigonometric functions, `exp`, `log`, `log1p` and `expm1` of numpy return
//! the bits of the C library on the reference platform (x86-64, AVX2, glibc), for arrays
//! and for scalars: the golden cases `pvlib/npmath/*` prove it for the argument ranges of
//! the PV model. The functions here are the remaining ones.

use eos_numeric::py;

/// Returns `np.radians(x)` (`np.deg2rad`): `x * (pi / 180)`.
#[must_use]
pub fn radians(x: f64) -> f64 {
    x * (std::f64::consts::PI / 180.0)
}

/// Returns `np.degrees(x)` (`np.rad2deg`): `x * (180 / pi)`.
#[must_use]
pub fn degrees(x: f64) -> f64 {
    x * (180.0 / std::f64::consts::PI)
}

/// Returns `np.cos(np.radians(x))`, `pvlib/tools.py:cosd`.
#[must_use]
pub fn cosd(x: f64) -> f64 {
    radians(x).cos()
}

/// Returns `np.sin(np.radians(x))`, `pvlib/tools.py:sind`.
#[must_use]
pub fn sind(x: f64) -> f64 {
    radians(x).sin()
}

/// Returns `np.degrees(np.arccos(x))`, `pvlib/tools.py:acosd`.
#[must_use]
pub fn acosd(x: f64) -> f64 {
    degrees(x.acos())
}

/// Returns `np.remainder(a, b)`, the `%` of numpy floats: the remainder has the sign of
/// `b`, and a divisor of 0 gives NaN where Python raises.
#[must_use]
pub fn remainder(a: f64, b: f64) -> f64 {
    let mut modulus = a % b;
    if b == 0.0 {
        return modulus;
    }
    if modulus == 0.0 {
        modulus = 0.0_f64.copysign(b);
    } else if (b < 0.0) != (modulus < 0.0) {
        modulus += b;
    }
    modulus
}

/// Returns `x ** y` of a float array and one exponent for every element (`np.power`
/// with a broadcast exponent, also `Series ** y`).
///
/// numpy has its own loops for five exponents: 2 is `x * x`, 0.5 is `sqrt`, -1 is
/// `1 / x`, 1 is `x` and 0 is 1. Every other exponent is `pow` of the C library, also
/// the exponents 3, 4, ... of polynomials.
#[must_use]
pub fn power_array(x: f64, y: f64) -> f64 {
    match y {
        2.0 => x * x,
        0.5 => x.sqrt(),
        -1.0 => 1.0 / x,
        1.0 => x,
        0.0 => 1.0,
        _ => py::pow(x, y),
    }
}

/// Returns `x ** y` of a numpy float scalar or a Python float: `pow` of the C library
/// for every exponent, 2, 0.5 and -1 included.
#[must_use]
pub fn power_scalar(x: f64, y: f64) -> f64 {
    py::pow(x, y)
}

/// Returns `np.fmax(a, b)`: the greater value, and the other one if one is NaN.
///
/// Of two zeros of different sign the result is `b`, as for `np.maximum`.
#[must_use]
pub fn fmax(a: f64, b: f64) -> f64 {
    if b.is_nan() || a > b { a } else { b }
}

/// Returns `np.fmin(a, b)`: the smaller value, and the other one if one is NaN.
#[must_use]
pub fn fmin(a: f64, b: f64) -> f64 {
    if b.is_nan() || a < b { a } else { b }
}

/// Returns `np.sign(x)`: -1, 0 or 1, and NaN for NaN. The sign of `-0.0` is `0.0`.
#[must_use]
pub fn sign(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Returns `float(flag)`: numpy multiplies by a bool array as by 1.0 and 0.0.
#[must_use]
pub fn flag(value: bool) -> f64 {
    if value { 1.0 } else { 0.0 }
}

/// Returns `np.digitize(x, bins)` for increasing `bins`: the number of bins that are not
/// greater than `x`, and `bins.len()` for a NaN.
#[must_use]
pub fn digitize(x: f64, bins: &[f64]) -> usize {
    if x.is_nan() {
        return bins.len();
    }
    bins.partition_point(|&edge| edge <= x)
}
