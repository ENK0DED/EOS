//! Scalar operations as Python computes them.
//!
//! `min`, `max`, `int()` and the results of `/`, `//` and `%` are the same in numba
//! compiled code, but the exceptions are not: compiled code raises with other messages and
//! does not raise at all where Python needs a larger int. Use [`crate::njit`] for the
//! divisions, `round()`, `math.floor()`, `math.ceil()` and `**` of compiled code.
//!
//! Every function is replayed against golden cases in `tests/golden_py.rs`.

use std::fmt;

use crate::PyException;

/// A division by zero, the `ZeroDivisionError` of Python.
///
/// Python floats, Python ints and numba compiled code raise it for `/`, `//` and `%` with
/// a divisor of 0. numpy arrays and numpy scalars do not: they return infinity or NaN.
///
/// The message belongs to the operation, the type of the operands and to whether the code
/// is compiled. `Display` writes the message of the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroDivisionError {
    /// `float division by zero`: `/` of Python floats.
    FloatDivision,
    /// `float floor division by zero`: `//` of Python floats.
    FloatFloorDivision,
    /// `float modulo by zero`: `%` of Python floats.
    FloatModulo,
    /// `integer division or modulo by zero`: `//` of Python ints.
    IntegerDivisionOrModulo,
    /// `integer modulo by zero`: `%` of Python ints and of ints in compiled code.
    IntegerModulo,
    /// `division by zero`: `/` and `//` of floats in compiled code, `/` of ints, and `**`
    /// with a negative int exponent in compiled code.
    Division,
    /// `modulo by zero`: `%` of floats in compiled code.
    Modulo,
    /// `integer division by zero`: `//` of ints in compiled code.
    IntegerDivision,
    /// `float divmod()`: `divmod` of Python floats.
    FloatDivmod,
    /// `integer divmod by zero`: `divmod` of ints in compiled code.
    IntegerDivmod,
}

impl ZeroDivisionError {
    /// The name of the Python exception, as golden cases record it.
    pub const NAME: &'static str = "ZeroDivisionError";
}

impl fmt::Display for ZeroDivisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FloatDivision => "float division by zero",
            Self::FloatFloorDivision => "float floor division by zero",
            Self::FloatModulo => "float modulo by zero",
            Self::IntegerDivisionOrModulo => "integer division or modulo by zero",
            Self::IntegerModulo => "integer modulo by zero",
            Self::Division => "division by zero",
            Self::Modulo => "modulo by zero",
            Self::IntegerDivision => "integer division by zero",
            Self::FloatDivmod => "float divmod()",
            Self::IntegerDivmod => "integer divmod by zero",
        })
    }
}

impl std::error::Error for ZeroDivisionError {}

impl PyException for ZeroDivisionError {
    fn class_name(&self) -> &'static str {
        Self::NAME
    }
}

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

/// Returns `a / b` of Python floats. In compiled code it is [`crate::njit::true_div`].
///
/// Use it where the divisor can be 0. Where the Python code rules that out right before
/// the division (`x / y if y > 0 else ...`), the plain `/` is the same.
///
/// # Errors
///
/// If `b` is 0 (of either sign), where Python raises `float division by zero`.
pub fn true_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::FloatDivision)
    } else {
        Ok(a / b)
    }
}

/// Returns `a / b` of Python ints: the exact quotient, rounded once to the nearest float.
///
/// For ints that a float holds exactly (up to 2^53) that is the division of the two
/// floats. Above, the two differ: `9007199254740993 / 3` is `3002399751580331.0` in
/// Python and `3002399751580330.5` as a division of floats, which is what compiled code
/// computes ([`crate::njit::true_div_int`]).
///
/// # Errors
///
/// If `b` is 0, where Python raises `division by zero`.
pub fn true_div_int(a: i64, b: i64) -> Result<f64, ZeroDivisionError> {
    /// The largest int up to which every int is a float.
    const EXACT: u64 = 1 << 53;
    if b == 0 {
        return Err(ZeroDivisionError::Division);
    }
    let (dividend, divisor) = (a.unsigned_abs(), b.unsigned_abs());
    #[allow(clippy::cast_precision_loss)]
    let magnitude = if dividend <= EXACT && divisor <= EXACT {
        dividend as f64 / divisor as f64
    } else {
        // Scale the dividend so that the int quotient has at least 55 bits: 53 for the
        // float, one to round by and at least one more below it. A remainder sets the
        // lowest bit, so the conversion to a float rounds the exact quotient.
        let wanted = 55 + i64::from(dividend.leading_zeros()) - i64::from(divisor.leading_zeros());
        let shift = u32::try_from(wanted).unwrap_or(0);
        let scaled = u128::from(dividend) << shift;
        let divisor = u128::from(divisor);
        let quotient = (scaled / divisor) | u128::from(scaled % divisor != 0);
        // The quotient is at least 2^-63: scaling back by a power of two is exact.
        let scale = f64::from_bits(u64::from(1023 - shift) << 52);
        quotient as f64 * scale
    };
    Ok(if (a < 0) == (b < 0) {
        magnitude
    } else {
        -magnitude
    })
}

/// Returns quotient and remainder of Python's float `divmod`, for a divisor that is not 0.
pub(crate) fn float_div_mod(a: f64, b: f64) -> (f64, f64) {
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

/// Returns `a // b` of Python floats: rounded towards minus infinity. In compiled code it
/// is [`crate::njit::floor_div`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `float floor division by zero`.
pub fn floor_div(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::FloatFloorDivision)
    } else {
        Ok(float_div_mod(a, b).0)
    }
}

/// Returns `a % b` of Python floats: with the sign of `b`. In compiled code it is
/// [`crate::njit::modulo`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `float modulo by zero`.
pub fn modulo(a: f64, b: f64) -> Result<f64, ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::FloatModulo)
    } else {
        Ok(float_div_mod(a, b).1)
    }
}

/// Returns `divmod(a, b)` of Python floats: `(a // b, a % b)`. In compiled code it is
/// [`crate::njit::divmod`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `float divmod()`: a message of its own, neither that
/// of `//` nor that of `%`.
pub fn divmod(a: f64, b: f64) -> Result<(f64, f64), ZeroDivisionError> {
    if b == 0.0 {
        Err(ZeroDivisionError::FloatDivmod)
    } else {
        Ok(float_div_mod(a, b))
    }
}

/// Returns `divmod(a, b)` of Python ints: `(a // b, a % b)`. In compiled code it is
/// [`crate::njit::divmod_int`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `integer division or modulo by zero`.
///
/// # Panics
///
/// For `divmod(i64::MIN, -1)`: the quotient is 2^63, which 64 bits do not hold, see
/// [`floor_div_int`].
pub fn divmod_int(a: i64, b: i64) -> Result<(i64, i64), ZeroDivisionError> {
    Ok((floor_div_int(a, b)?, modulo_int(a, b)?))
}

/// Returns quotient and remainder of the floor division of ints, for a divisor that is
/// neither 0 nor -1 with the dividend `i64::MIN`.
pub(crate) fn int_div_mod(a: i64, b: i64) -> (i64, i64) {
    let quotient = a / b;
    let remainder = a % b;
    if remainder != 0 && (remainder < 0) != (b < 0) {
        (quotient - 1, remainder + b)
    } else {
        (quotient, remainder)
    }
}

/// Returns `a // b` of Python ints: rounded towards minus infinity, where Rust's `/`
/// rounds towards zero. In compiled code it is [`crate::njit::floor_div_int`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `integer division or modulo by zero`.
///
/// # Panics
///
/// For `i64::MIN // -1`: the Python int grows to 2^63, which 64 bits do not hold. Code
/// that can reach it needs a wider type. (Compiled code returns 0 there.)
pub fn floor_div_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError::IntegerDivisionOrModulo);
    }
    assert!(
        !(a == i64::MIN && b == -1),
        "i64::MIN // -1 is 2^63 in Python, which does not fit 64 bits"
    );
    Ok(int_div_mod(a, b).0)
}

/// Returns `a % b` of Python ints: with the sign of `b`, where Rust's `%` has the sign of
/// `a`. In compiled code it is [`crate::njit::modulo_int`].
///
/// # Errors
///
/// If `b` is 0, where Python raises `integer modulo by zero`.
pub fn modulo_int(a: i64, b: i64) -> Result<i64, ZeroDivisionError> {
    if b == 0 {
        return Err(ZeroDivisionError::IntegerModulo);
    }
    if b == -1 {
        // Also for i64::MIN, whose quotient does not fit.
        return Ok(0);
    }
    Ok(int_div_mod(a, b).1)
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

/// The `OverflowError` of `round(x, ndigits)`: the rounded value is larger than the
/// largest float.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundOverflowError;

impl fmt::Display for RoundOverflowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("rounded value too large to represent")
    }
}

impl std::error::Error for RoundOverflowError {}

impl PyException for RoundOverflowError {
    fn class_name(&self) -> &'static str {
        "OverflowError"
    }
}

/// The largest digit count that can change a float: beyond it `round()` returns `x`.
const NDIGITS_MAX: i64 = 323;

/// The smallest digit count that leaves something of a float: below it `round()` returns
/// a zero.
const NDIGITS_MIN: i64 = -308;

/// Returns `x >= 0` rounded to a multiple of `10^tens` (`tens >= 1`), halves to even on
/// the exact decimal value, as the nearest float. Infinity if that is too large.
fn round_to_tens(x: f64, tens: usize) -> f64 {
    // All digits of the exact value: a float has at most 1074 decimals.
    let text = format!("{x:.1074}");
    let (whole, fraction) = text.split_once('.').expect("a decimal point");
    let whole = whole.as_bytes();
    let kept = whole.len().saturating_sub(tens);
    // The digits that are dropped: the last `tens` digits of the whole part (with leading
    // zeros if it is shorter) and the fraction.
    let first_dropped = if tens > whole.len() {
        b'0'
    } else {
        whole[kept]
    };
    let rest_is_zero = whole[(kept + 1).min(whole.len())..]
        .iter()
        .chain(fraction.as_bytes())
        .all(|&digit| digit == b'0');
    let last_kept_is_odd = kept > 0 && (whole[kept - 1] - b'0') % 2 == 1;
    let up = first_dropped > b'5' || (first_dropped == b'5' && (!rest_is_zero || last_kept_is_odd));
    let mut digits = whole[..kept].to_vec();
    if up {
        let mut position = digits.len();
        loop {
            if position == 0 {
                digits.insert(0, b'1');
                break;
            }
            position -= 1;
            if digits[position] == b'9' {
                digits[position] = b'0';
            } else {
                digits[position] += 1;
                break;
            }
        }
    }
    if digits.is_empty() {
        return 0.0;
    }
    digits.resize(digits.len() + tens, b'0');
    String::from_utf8(digits)
        .expect("decimal digits")
        .parse()
        .expect("decimal digits are a float")
}

/// Returns `round(x, ndigits)` of a Python float, for every digit count.
///
/// Python rounds the exact decimal expansion of the float to `ndigits` decimals (halves to
/// even) and returns the float nearest to that decimal. That is not
/// `(x * 10^n).round() / 10^n`, which compiled code and numpy compute, see
/// [`crate::njit::round_digits`] and [`crate::np::round_digits`]: `round(2.675, 2)` is
/// `2.67` in Python and `2.68` there.
///
/// A negative count rounds to tens, hundreds and so on. NaN and infinities are returned as
/// they are.
///
/// # Errors
///
/// If the rounded value is larger than the largest float, where Python raises
/// `OverflowError`. That needs a negative digit count.
pub fn round_ndigits(x: f64, ndigits: i64) -> Result<f64, RoundOverflowError> {
    if !x.is_finite() || ndigits > NDIGITS_MAX {
        return Ok(x);
    }
    if ndigits < NDIGITS_MIN {
        return Ok(0.0 * x);
    }
    if ndigits >= 0 {
        let decimals = usize::try_from(ndigits).expect("at most 323");
        // Rust formats the exact value correctly rounded, halves to even, like Python's dtoa.
        return Ok(format!("{x:.decimals$}")
            .parse()
            .expect("a formatted float is a float"));
    }
    let tens = usize::try_from(-ndigits).expect("at most 308");
    let rounded = round_to_tens(x.abs(), tens);
    if rounded.is_infinite() {
        return Err(RoundOverflowError);
    }
    Ok(rounded.copysign(x))
}

/// Returns `round(x, ndigits)` of a Python float for `ndigits >= 0`, see
/// [`round_ndigits`].
#[must_use]
pub fn round_digits(x: f64, ndigits: usize) -> f64 {
    let ndigits = i64::try_from(ndigits).unwrap_or(i64::MAX);
    round_ndigits(x, ndigits).expect("rounding to decimals does not overflow")
}

/// The exception of `math.floor(x)`, `math.ceil(x)` and `int(x)` of a Python float that
/// is not a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatToIntError {
    /// `ValueError`: the float is NaN.
    NaN,
    /// `OverflowError`: the float is an infinity.
    Infinity,
}

impl fmt::Display for FloatToIntError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NaN => "cannot convert float NaN to integer",
            Self::Infinity => "cannot convert float infinity to integer",
        })
    }
}

impl std::error::Error for FloatToIntError {}

impl PyException for FloatToIntError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::NaN => "ValueError",
            Self::Infinity => "OverflowError",
        }
    }
}

/// Returns the int of a float without fraction, as Python converts it.
fn whole_to_int(x: f64, rounded: f64) -> Result<i64, FloatToIntError> {
    if x.is_nan() {
        return Err(FloatToIntError::NaN);
    }
    if x.is_infinite() {
        return Err(FloatToIntError::Infinity);
    }
    Ok(int(rounded).unwrap_or_else(|| {
        panic!("the Python int of {x:?} does not fit 64 bits: the port needs a wider type")
    }))
}

/// Returns `math.floor(x)` of a Python float: an int, not a float.
///
/// In compiled code it is [`crate::njit::floor`], which does not raise. `np.floor` returns
/// a float: write `x.floor()` for it.
///
/// # Errors
///
/// For NaN and infinities, where Python raises.
///
/// # Panics
///
/// For a value outside 64 bits, where Python returns a larger int.
pub fn floor(x: f64) -> Result<i64, FloatToIntError> {
    whole_to_int(x, x.floor())
}

/// Returns `math.ceil(x)` of a Python float: an int, not a float.
///
/// In compiled code it is [`crate::njit::ceil`], which does not raise. `np.ceil` returns a
/// float: write `x.ceil()` for it.
///
/// # Errors
///
/// For NaN and infinities, where Python raises.
///
/// # Panics
///
/// For a value outside 64 bits, where Python returns a larger int.
pub fn ceil(x: f64) -> Result<i64, FloatToIntError> {
    whole_to_int(x, x.ceil())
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
/// `**` of a numpy scalar (`np.float64(x) ** 2`) is this `pow()` too. For numpy arrays
/// `x ** 2` is `x * x` and `x ** 0.5` is `sqrt(x)`, see [`crate::np::power`]. In compiled
/// code `x ** 2` with an int exponent is a product, see [`crate::njit::pow_int`].
///
/// Only for arguments where Python calls `pow()` and returns its result: Python raises
/// for `0.0` with a negative exponent and on overflow, has own results for NaN,
/// infinities and bases of 1 and -1, and returns a complex number for a negative base
/// with a fractional exponent. [`pow_checked`] does all of that.
#[must_use]
#[inline(never)]
pub fn pow(x: f64, y: f64) -> f64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that may call powf"
    )]
    std::hint::black_box(x).powf(std::hint::black_box(y))
}

/// An exception of `x ** y` of Python floats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowError {
    /// `ZeroDivisionError`: a base of 0 with a negative finite exponent.
    ZeroToNegativePower,
    /// `OverflowError`: the result is larger than the largest float.
    Overflow,
}

impl fmt::Display for PowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ZeroToNegativePower => "0.0 cannot be raised to a negative power",
            // Python reports the error of the C library with its number.
            Self::Overflow => "(34, 'Numerical result out of range')",
        })
    }
}

impl std::error::Error for PowError {}

impl PyException for PowError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::ZeroToNegativePower => ZeroDivisionError::NAME,
            Self::Overflow => "OverflowError",
        }
    }
}

/// Returns `x ** y` of Python floats for all arguments: [`pow`] with the special cases and
/// the exceptions of Python.
///
/// Python decides these itself before it calls `pow()`: an exponent of 0 gives 1 (also
/// for NaN), an infinite exponent is handled before a base of 0 (`0.0 ** -inf` is
/// infinity and does not raise), and a base of 1 or -1 gives 1 or -1.
///
/// # Errors
///
/// For a base of 0 with a negative finite exponent and for a result beyond the largest
/// float, where Python raises. A result that underflows to 0 is returned.
///
/// # Panics
///
/// For a negative base with an exponent that is not whole, where Python returns a complex
/// number.
pub fn pow_checked(x: f64, y: f64) -> Result<f64, PowError> {
    if y == 0.0 {
        return Ok(1.0);
    }
    if x.is_nan() {
        return Ok(x);
    }
    if y.is_nan() {
        return Ok(if x == 1.0 { 1.0 } else { y });
    }
    if y.is_infinite() {
        let size = x.abs();
        return Ok(if size == 1.0 {
            1.0
        } else if (y > 0.0) == (size > 1.0) {
            f64::INFINITY
        } else {
            0.0
        });
    }
    let odd = y.abs() % 2.0 == 1.0;
    if x.is_infinite() {
        return Ok(match (y > 0.0, odd) {
            (true, true) => x,
            (true, false) => f64::INFINITY,
            (false, true) => 0.0_f64.copysign(x),
            (false, false) => 0.0,
        });
    }
    if x == 0.0 {
        if y < 0.0 {
            return Err(PowError::ZeroToNegativePower);
        }
        return Ok(if odd { x } else { 0.0 });
    }
    let negate = x < 0.0 && odd;
    assert!(
        x > 0.0 || y == y.floor(),
        "{x:?} ** {y:?} is a complex number in Python"
    );
    let size = x.abs();
    if size == 1.0 {
        return Ok(if negate { -1.0 } else { 1.0 });
    }
    let power = pow(size, y);
    if power.is_infinite() {
        return Err(PowError::Overflow);
    }
    Ok(if negate { -power } else { power })
}
