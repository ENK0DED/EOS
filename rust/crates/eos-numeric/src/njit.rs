//! What numba 0.68 compiled code computes differently from Python and numpy.
//!
//! Inside a function compiled with `njit`:
//!
//! - `/`, `//` and `%` raise `ZeroDivisionError` like Python, but with other messages, and
//!   `//` and `%` of ints return 0 where the Python int would outgrow 64 bits.
//! - `round()`, `math.floor()` and `math.ceil()` return 64 bit ints without raising, and
//!   `round(x, ndigits)` scales by a power of ten instead of rounding the decimal value.
//! - `/` of ints divides the two ints as floats, where Python divides them exactly.
//! - `**` with an int exponent is a chain of products, not `pow()`. With a float exponent
//!   it is `pow()`, but the compiler replaces the call for the constant exponents `2.0`,
//!   `0.5`, `-1.0`, `1.0` and `0.0` ([`pow_const`]) and for the constant bases `1.0` and
//!   the powers of two from `2^-62` to `2^62` ([`pow_const_base`]).
//! - `divmod` raises with messages of its own ([`divmod`], [`divmod_int`]).
//! - The methods of a numpy array are numba's own loops, not numpy's. Their results
//!   differ from numpy's in the last bits (`sum`) and in the sign of a zero (`max`, `min`),
//!   and `np.clip` skips a NaN bound.
//! - `range(start, stop)` takes its number of positions in 64 bits that wrap ([`range`]).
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

/// Returns `divmod(a, b)` of floats in compiled code: `(a // b, a % b)`.
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `modulo by zero` (not the `division by zero` of
/// `//`, and not Python's `float divmod()`).
pub fn divmod(a: f64, b: f64) -> Result<(f64, f64), ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::Modulo)
    } else {
        Ok(py::float_div_mod(a, b))
    }
}

/// Returns `divmod(a, b)` of ints in compiled code: `(a // b, a % b)`.
///
/// `divmod(i64::MIN, -1)` is `(0, 0)`, like [`floor_div_int`] and [`modulo_int`].
///
/// # Errors
///
/// If `b` is 0, where compiled code raises `integer divmod by zero`.
pub fn divmod_int(a: i64, b: i64) -> Result<(i64, i64), ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError::IntegerDivmod);
    }
    if a == i64::MIN && b == -1 {
        return Ok((0, 0));
    }
    Ok(py::int_div_mod(a, b))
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
/// For the exponent `i64::MIN`, where compiled code raises `OverflowError("")` for every
/// base (it cannot negate the exponent). No call site of the reference has an int
/// exponent in a variable, so the exception has no error type here: a port that gets one
/// must return it instead (`rust/PORTING.md`).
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
/// constant in the source (`x ** 0.5`), a module constant, or one that it can derive.
///
/// `**` with a float exponent is `pow()`, but the compiler (LLVM) replaces the call for
/// five exponents:
///
/// | exponent | compiled code computes | differs from `pow()` |
/// |---|---|---|
/// | `2.0` | `x * x` | in the last bit, for 678 of a million probed bases |
/// | `0.5` | the square root, with `pow`'s results for minus infinity and `-0.0` | in the last bit, for 450 of a million |
/// | `-1.0` | `1.0 / x` | in the last bit, for 770 of a million |
/// | `1.0` | `x` itself | for a signalling NaN, which `pow()` returns as a quiet one |
/// | `0.0`, `-0.0` | `1.0` | for a signalling NaN, where `pow()` returns NaN |
///
/// The signalling NaN of `x ** 1.0` is not only another NaN: `(x ** 1.0) ** y` with `y` in
/// a variable is `pow()` of that NaN, which is NaN for `y = 0.0`, where `pow()` of a quiet
/// NaN is `1.0`.
///
/// Every other exponent is [`crate::py::pow`]: measured for `-0.5`, `-2.0`, `1.5`, `2.5`,
/// `3.0`, `-3.0`, `4.0`, `8.0`, `16.0`, `0.25`, `0.75` and `1 / 3` on a million bases
/// each. So is every exponent in a variable that the compiler cannot see through.
/// `math.pow(x, c)` and `np.power(x, c)` in compiled code are the same as `x ** c`. For a
/// constant *base* see [`pow_const_base`].
///
/// Whether the compiler knows an exponent that is not written at the `**` is not visible
/// in the Python source: record a golden case of such a function.
#[must_use]
pub fn pow_const(x: f64, y: f64) -> f64 {
    if y == 0.0 {
        1.0
    } else if y == 1.0 {
        x
    } else if y == 2.0 {
        x * x
    } else if y == 0.5 {
        if x == f64::NEG_INFINITY {
            f64::INFINITY
        } else {
            x.sqrt().abs()
        }
    } else if y == -1.0 {
        1.0 / x
    } else {
        py::pow(x, y)
    }
}

/// The largest `n` for which the compiler replaces `pow(2^n, y)` and `pow(2^-n, y)`.
const POW_BASE_MAX_LOG2: i32 = 62;

/// Returns `n` if `base` is `2^n` with `1 <= |n| <= 62`.
fn replaced_power_of_two(base: f64) -> Option<f64> {
    const MANTISSA: u64 = (1 << 52) - 1;
    let bits = base.to_bits();
    let exponent = i32::try_from(bits >> 52).ok()?;
    // Positive, normal (no subnormal, infinity or NaN) and with no mantissa bit set.
    if !(1..0x7ff).contains(&exponent) || bits & MANTISSA != 0 {
        return None;
    }
    let log2 = exponent - 1023;
    (log2 != 0 && log2.abs() <= POW_BASE_MAX_LOG2).then(|| f64::from(log2))
}

/// Returns `base ** y` of compiled code for a float base that the compiler knows: a
/// constant in the source (`2.0 ** y`), a module constant, or one that it can derive.
///
/// The compiler (LLVM) replaces the `pow()` call for two kinds of base:
///
/// - `1.0 ** y` is `1.0`, also for a signalling NaN, where `pow()` returns NaN.
/// - A power of two from `2^-62` to `2^62` (`2.0`, `4.0`, `0.5`, `0.25`, ...) with the
///   exponent `n`: `(2^n) ** y` is `exp2(y * n)` of the C library. It differs from
///   `pow()` in the last bit: for 856 of a million probed exponents with the base `2.0`,
///   and for 76 630 with `8.0`, where `3 * y` rounds.
///
/// The compiler writes the product in three forms, read in its output for every `n` from
/// -64 to 64: `exp2(y)` for `2.0`, `exp2(-y)` for `0.5`, and `exp2(y * n)` for the other
/// 122 bases. They give the same number, but not the same NaN: the negation of `0.5 ** y`
/// turns the sign of a NaN exponent around (`0.5 ** nan` has the sign bit set), the
/// product keeps it.
///
/// Every other base is [`crate::py::pow`]: measured for `10.0`, `e`, `3.0`, `100.0`,
/// `0.1`, `0.0`, `-2.0`, `2^63`, `2^-63` and beyond on a million exponents each. So is a
/// base in a variable. `math.pow(c, y)` and `np.power(c, y)` in compiled code are the same
/// as `c ** y`. No compiled function of the reference has such an expression today.
#[must_use]
pub fn pow_const_base(base: f64, y: f64) -> f64 {
    if base == 1.0 {
        1.0
    } else if let Some(log2) = replaced_power_of_two(base) {
        // A product with -1.0 keeps the sign of a NaN, the negation does not.
        if log2 == -1.0 {
            exp2(-y)
        } else {
            exp2(y * log2)
        }
    } else {
        py::pow(base, y)
    }
}

/// Returns `exp2(x)` of the C library, in every build profile.
#[inline(never)]
fn exp2(x: f64) -> f64 {
    std::hint::black_box(x).exp2()
}

/// Returns `round(x, ndigits)` of a float in compiled code.
///
/// numba scales by a power of ten, rounds to the nearest int (halves to even) and scales
/// back. Python rounds the exact decimal value ([`crate::py::round_ndigits`]), so the two
/// differ where the scaled value is not exact: `round(2.675, 2)` is `2.68` here and `2.67`
/// in Python.
///
/// # Panics
///
/// For the digit count `i64::MIN` with a finite `x`, where compiled code raises
/// `OverflowError("")` (it cannot negate the count). No call site of the reference has a
/// digit count in a variable, so the exception has no error type here: a port that gets
/// one must return it instead (`rust/PORTING.md`).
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

/// Returns the positions of `range(start, stop)` of compiled code.
///
/// The loop takes `stop - start` positions from `start` on, and none if that difference is
/// not positive. numba takes the difference in 64 bits, and where it does not fit, it
/// wraps (measured on numba 0.68.1, golden case `numeric/njit_range`). So
/// `range(1, i64::MIN)` takes `i64::MAX` positions from 1 on, which is how a count that
/// `int()` made of a NaN runs a loop, and `range(-1, i64::MAX)` takes none. Python itself
/// takes no position for a stop below the start and all of them for the second. The
/// positions wrap like the difference: `range(i64::MAX, i64::MIN + 1)` takes two,
/// `i64::MAX` and then `i64::MIN`.
pub fn range(start: i64, stop: i64) -> impl Iterator<Item = i64> {
    let count = stop.wrapping_sub(start).max(0);
    // The counter of compiled code wraps: after `i64::MAX` comes `i64::MIN`.
    (0..count).map(move |step| start.wrapping_add(step))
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

#[cfg(test)]
mod tests {
    use super::{pow_int, round_digits};

    #[test]
    #[should_panic(expected = "the exponent i64::MIN")]
    fn the_smallest_int_exponent_panics_where_compiled_code_raises() {
        let _ = pow_int(1.5, i64::MIN);
    }

    #[test]
    #[should_panic(expected = "the digit count i64::MIN")]
    fn the_smallest_digit_count_panics_where_compiled_code_raises() {
        let _ = round_digits(1.5, i64::MIN);
    }

    #[test]
    fn the_smallest_digit_count_returns_what_is_not_finite() {
        // round(nan, -2**63) is nan and round(inf, -2**63) is inf in compiled code.
        assert!(round_digits(f64::NAN, i64::MIN).is_nan());
        assert_eq!(round_digits(f64::INFINITY, i64::MIN), f64::INFINITY);
    }
}
