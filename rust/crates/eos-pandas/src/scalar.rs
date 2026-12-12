//! Single values: elements of an `object` column, labels, names, fill values and the
//! results of reductions, with the Python or numpy type the reference returns.

use std::fmt;

use eos_numeric::pyfmt;

/// A Python or numpy scalar.
///
/// The type is part of a result: `Series.sum()` of float64 values is an `np.float64`
/// ([`Scalar::NpFloat64`]), `Series.nunique()` a Python `int` ([`Scalar::Int`]), and a
/// float64 element read through `.loc` an `np.float64` again.
#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    /// Python `None`.
    None,
    /// Python `bool`.
    Bool(bool),
    /// Python `int` (within 64 bits).
    Int(i64),
    /// Python `float`.
    Float(f64),
    /// Python `str`.
    Str(String),
    /// `np.bool_`.
    NpBool(bool),
    /// `np.int64`.
    NpInt64(i64),
    /// `np.float64`.
    NpFloat64(f64),
}

impl Scalar {
    /// Returns the Python scalar of a numpy scalar (`maybe_box_native`, `.item()`), other
    /// scalars as they are.
    #[must_use]
    pub fn native(self) -> Self {
        match self {
            Self::NpBool(b) => Self::Bool(b),
            Self::NpInt64(i) => Self::Int(i),
            Self::NpFloat64(x) => Self::Float(x),
            other => other,
        }
    }

    /// Returns whether pandas takes the value for missing (`pd.isna`): `None` and NaN.
    #[must_use]
    pub fn is_na(&self) -> bool {
        match self {
            Self::None => true,
            Self::Float(x) | Self::NpFloat64(x) => x.is_nan(),
            _ => false,
        }
    }

    /// Returns the value as a float if it is a number: an int, a float or a bool.
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match *self {
            Self::Bool(b) | Self::NpBool(b) => Some(if b { 1.0 } else { 0.0 }),
            #[allow(clippy::cast_precision_loss)]
            Self::Int(i) | Self::NpInt64(i) => Some(i as f64),
            Self::Float(x) | Self::NpFloat64(x) => Some(x),
            Self::None | Self::Str(_) => None,
        }
    }

    /// Returns whether the value is a bool (Python or numpy).
    #[must_use]
    pub fn is_bool(&self) -> bool {
        matches!(self, Self::Bool(_) | Self::NpBool(_))
    }

    /// Returns the value as an int if it is an int (Python or numpy), not a bool.
    #[must_use]
    pub fn as_int(&self) -> Option<i64> {
        match *self {
            Self::Int(i) | Self::NpInt64(i) => Some(i),
            _ => None,
        }
    }

    /// Returns the value as a float if it is a float (Python or numpy).
    #[must_use]
    pub fn as_float(&self) -> Option<f64> {
        match *self {
            Self::Float(x) | Self::NpFloat64(x) => Some(x),
            _ => None,
        }
    }

    /// Returns Python's `a == b` of two scalars: numbers compare by value across types
    /// (`1 == 1.0 == True`), NaN equals nothing.
    #[must_use]
    pub fn py_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::Int(a) | Self::NpInt64(a), Self::Int(b) | Self::NpInt64(b)) => a == b,
            _ => match (self.as_number(), other.as_number()) {
                (Some(a), Some(b)) => numbers_equal(self, a, other, b),
                _ => false,
            },
        }
    }

    /// Returns the equality of pandas' hash tables: [`Scalar::py_eq`], and NaN equals NaN.
    #[must_use]
    pub fn table_eq(&self, other: &Self) -> bool {
        match (self.as_float(), other.as_float()) {
            (Some(a), Some(b)) if a.is_nan() && b.is_nan() => true,
            _ => self.py_eq(other),
        }
    }

    /// Returns `type(value).__name__`.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::None => "NoneType",
            Self::Bool(_) | Self::NpBool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::NpInt64(_) => "int64",
            Self::NpFloat64(_) => "float64",
        }
    }

    /// Returns Python's `repr` of the value, as `KeyError` shows a label.
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            Self::None => "None".to_owned(),
            Self::Bool(b) | Self::NpBool(b) => if *b { "True" } else { "False" }.to_owned(),
            Self::Int(i) | Self::NpInt64(i) => i.to_string(),
            Self::Float(x) | Self::NpFloat64(x) => pyfmt::float_repr(*x),
            Self::Str(s) => str_repr(s),
        }
    }
}

/// Compares two numbers exactly, as Python compares an int with a float.
fn numbers_equal(a: &Scalar, x: f64, b: &Scalar, y: f64) -> bool {
    match (a.as_int(), b.as_int()) {
        (Some(i), None) => int_equals_float(i, y),
        (None, Some(j)) => int_equals_float(j, x),
        _ => x == y,
    }
}

impl Scalar {
    /// Returns the order of two numbers as `<` of an object array orders them, `None`
    /// for NaN and for values that are not numbers (`None`, strings).
    ///
    /// Python's ints and floats (and bools, which are ints) compare exactly: `2**53 + 1`
    /// is greater than `2**53` and than `float(2**53)`. A numpy float, or a numpy int
    /// against a float, converts both sides to float64 first (numpy's promotion), so
    /// `np.float64(2**53) < 2**53 + 1` is false.
    #[must_use]
    pub fn number_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        let integer = |s: &Self| match *s {
            Self::Bool(b) | Self::NpBool(b) => Some(i64::from(b)),
            Self::Int(i) | Self::NpInt64(i) => Some(i),
            _ => None,
        };
        let numpy_float = |a: &Self, b: &Self| {
            matches!(a, Self::NpFloat64(_))
                || (matches!(a, Self::NpInt64(_)) && b.as_float().is_some())
        };
        if numpy_float(self, other) || numpy_float(other, self) {
            return self.as_number()?.partial_cmp(&other.as_number()?);
        }
        match (integer(self), integer(other)) {
            (Some(a), Some(b)) => Some(a.cmp(&b)),
            (Some(a), None) => int_cmp_float(a, other.as_float()?),
            (None, Some(b)) => int_cmp_float(b, self.as_float()?).map(std::cmp::Ordering::reverse),
            (None, None) => self.as_float()?.partial_cmp(&other.as_float()?),
        }
    }
}

/// Returns Python's order of an int and a float: exact, `None` for NaN.
#[must_use]
pub fn int_cmp_float(i: i64, x: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if x.is_nan() {
        return None;
    }
    // Every float from 2**63 on is past every int64, and so is every one below -2**63.
    if x >= 9_223_372_036_854_775_808.0 {
        return Some(Ordering::Less);
    }
    if x < -9_223_372_036_854_775_808.0 {
        return Some(Ordering::Greater);
    }
    let whole = x.trunc();
    // `whole` is in [-2**63, 2**63), so it converts exactly.
    #[allow(clippy::cast_possible_truncation)]
    let truncated = whole as i64;
    Some(match i.cmp(&truncated) {
        Ordering::Equal if x > whole => Ordering::Less,
        Ordering::Equal if x < whole => Ordering::Greater,
        order => order,
    })
}

/// Returns Python's `i == x` for an int and a float: exact, not by rounding `i`.
#[must_use]
pub fn int_equals_float(i: i64, x: f64) -> bool {
    #[allow(clippy::cast_precision_loss)]
    let rounded = i as f64;
    if rounded != x {
        return false;
    }
    // `i as f64` rounds above 2**53; equal only if the float converts back exactly.
    if x >= 9_223_372_036_854_775_808.0 {
        return false;
    }
    #[allow(clippy::cast_possible_truncation)]
    let back = x as i64;
    back == i
}

/// Returns Python's `repr` of a string ([`eos_pvlib::pystr::repr`]): single quotes unless
/// the text holds one and no double quote, characters that `str.isprintable()` refuses
/// escaped.
#[must_use]
pub fn str_repr(text: &str) -> String {
    eos_pvlib::pystr::repr(text)
}

impl fmt::Display for Scalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Str(s) => f.write_str(s),
            other => f.write_str(&other.repr()),
        }
    }
}
