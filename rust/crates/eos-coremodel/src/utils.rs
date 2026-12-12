//! `akkudoktoreos/utils/utils.py`: `NumpyEncoder`, the JSON encoder that writes numpy
//! arrays and scalars.
//!
//! The numpy objects are [`NumpyArray`] and [`NumpyScalar`], values of the extension point
//! of `eos-pydantic` ([`Value::Ext`]), so that they stand in dicts and lists as in Python.
//! A scalar has the `str` and `repr` of numpy 2 ([`NumpyScalar::text`]); the `repr` and
//! `str` of an array (numpy's array printing) are not ported: no function here writes
//! them.
//!
//! `UtilsCommonSettings` of the module is a `SettingsBaseModel` of `config/configabc.py`,
//! which this crate does not port.

use std::sync::Arc;

use eos_pydantic::value::{ExtObject, ExtValue, Int, Value};

use crate::error::{PyError, PyResult};
use crate::pyjson;

/// An element of a numpy array, or a numpy scalar, with its dtype.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumpyScalar {
    /// `np.float64`.
    F64(f64),
    /// `np.float32`.
    F32(f32),
    /// `np.int64`.
    I64(i64),
    /// `np.int32`.
    I32(i32),
    /// `np.int8`.
    I8(i8),
    /// `np.uint8`.
    U8(u8),
    /// `np.uint64`.
    U64(u64),
    /// `np.bool_`.
    Bool(bool),
}

impl NumpyScalar {
    /// `scalar.item()`: the Python value (a float32 widened exactly to a float).
    #[must_use]
    pub fn item(self) -> Value {
        match self {
            Self::F64(x) => Value::Float(x),
            Self::F32(x) => Value::Float(f64::from(x)),
            Self::I64(x) => Value::from(x),
            Self::I32(x) => Value::from(i64::from(x)),
            Self::I8(x) => Value::from(i64::from(x)),
            Self::U8(x) => Value::from(i64::from(x)),
            Self::U64(x) => Value::Int(Int::from_big(num_bigint::BigInt::from(x))),
            Self::Bool(x) => Value::Bool(x),
        }
    }

    /// `str(scalar)` of numpy 2.4: a float64 as Python's `repr` of the float; a float32
    /// with its shortest digits, positional when it is 0 or `1e-4 <= |x| < 1e6` (the lower
    /// bound compared as float64), else scientific with an exponent of at least two digits
    /// (`1e-04`, `1.6777216e+07`); ints in decimal; a bool as `True` or `False`.
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::F64(x) => eos_numeric::pyfmt::float_repr(x),
            Self::F32(x) => float32_text(x),
            Self::I64(x) => x.to_string(),
            Self::I32(x) => x.to_string(),
            Self::I8(x) => x.to_string(),
            Self::U8(x) => x.to_string(),
            Self::U64(x) => x.to_string(),
            Self::Bool(x) => if x { "True" } else { "False" }.to_owned(),
        }
    }

    /// `repr(scalar)` of numpy 2.4: `np.float32(0.1)`, `np.int64(-5)`, `np.True_`.
    #[must_use]
    pub fn repr(self) -> String {
        match self {
            Self::Bool(true) => "np.True_".to_owned(),
            Self::Bool(false) => "np.False_".to_owned(),
            other => format!("np.{}({})", other.class_name(), other.text()),
        }
    }

    /// The name of the class (`type(scalar).__name__`).
    #[must_use]
    pub fn class_name(self) -> &'static str {
        match self {
            Self::F64(_) => "float64",
            Self::F32(_) => "float32",
            Self::I64(_) => "int64",
            Self::I32(_) => "int32",
            Self::I8(_) => "int8",
            Self::U8(_) => "uint8",
            Self::U64(_) => "uint64",
            Self::Bool(_) => "bool",
        }
    }
}

/// A numpy array: its shape and its elements in C order.
#[derive(Debug, Clone, PartialEq)]
pub struct NumpyArray {
    /// `array.shape`.
    pub shape: Vec<usize>,
    /// The elements in C order, all of one dtype.
    pub data: Vec<NumpyScalar>,
}

impl NumpyArray {
    /// `array.tolist()`: nested lists of Python values, a Python value for no dimension.
    #[must_use]
    pub fn tolist(&self) -> Value {
        fn nest(shape: &[usize], data: &[NumpyScalar]) -> Value {
            let Some((&first, rest)) = shape.split_first() else {
                return data.first().map_or(Value::None, |x| x.item());
            };
            let step: usize = rest.iter().product();
            Value::List(
                (0..first)
                    .map(|i| nest(rest, data.get(i * step..(i + 1) * step).unwrap_or(&[])))
                    .collect(),
            )
        }
        nest(&self.shape, &self.data)
    }
}

const UNPORTED_REPR: &str = "<numpy object: repr not ported>";

/// `str` of a float32 scalar (`genfloattype_str` with `format_float_positional` or
/// `format_float_scientific`, `unique=True`).
fn float32_text(x: f32) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let magnitude = x.abs();
    if magnitude == 0.0 {
        return format!("{sign}0.0");
    }
    // The shortest digits that read back as this float32, and the decimal exponent. Of two
    // shortest candidates as near, numpy (Dragon4) takes the one the exact value rounds to
    // half to even, which the formatting with that many digits gives; Rust's shortest
    // form may take the other.
    let shortest = format!("{magnitude:e}");
    let count = shortest.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.chars().filter(char::is_ascii_digit).count()
    });
    let rounded = format!("{magnitude:.*e}", count.saturating_sub(1));
    let shortest = if rounded.parse::<f32>().ok() == Some(magnitude) {
        rounded
    } else {
        shortest
    };
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let wide = f64::from(magnitude);
    if (1e-4..1e6).contains(&wide) {
        if exponent < 0 {
            let zeros = "0".repeat(exponent.unsigned_abs() as usize - 1);
            return format!("{sign}0.{zeros}{digits}");
        }
        let whole = exponent as usize + 1;
        if digits.len() <= whole {
            let zeros = "0".repeat(whole - digits.len());
            return format!("{sign}{digits}{zeros}.0");
        }
        let (integer, fraction) = digits.split_at(whole);
        return format!("{sign}{integer}.{fraction}");
    }
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    let exponent_sign = if exponent < 0 { '-' } else { '+' };
    format!(
        "{sign}{first}{point}{rest}e{exponent_sign}{:02}",
        exponent.unsigned_abs()
    )
}

impl ExtObject for NumpyArray {
    fn type_name(&self) -> &str {
        "ndarray"
    }

    fn repr(&self) -> String {
        UNPORTED_REPR.to_owned()
    }

    fn str(&self) -> String {
        UNPORTED_REPR.to_owned()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "ndarray"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        "<class 'numpy.ndarray'>".to_owned()
    }
}

impl ExtObject for NumpyScalar {
    fn type_name(&self) -> &str {
        self.class_name()
    }

    fn repr(&self) -> String {
        NumpyScalar::repr(*self)
    }

    fn str(&self) -> String {
        self.text()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "generic" || class == self.class_name()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        format!("<class 'numpy.{}'>", self.class_name())
    }
}

impl NumpyArray {
    /// The array as a value.
    #[must_use]
    pub fn value(self) -> Value {
        Value::Ext(ExtValue(Arc::new(self)))
    }
}

impl NumpyScalar {
    /// The scalar as a value.
    #[must_use]
    pub fn value(self) -> Value {
        Value::Ext(ExtValue(Arc::new(self)))
    }
}

/// `NumpyEncoder.convert_numpy(obj)`: an array as `tolist()` with the NaN items of the top
/// level as `None`, a numpy scalar as `item()`, anything else unchanged; with whether it
/// converted.
///
/// # Errors
///
/// `TypeError` of an array without dimensions, whose `tolist()` is no list
/// (`'float' object is not iterable`).
pub fn convert_numpy(obj: &Value) -> PyResult<(Value, bool)> {
    if let Value::Ext(ext) = obj {
        if let Some(array) = ext.0.as_any().downcast_ref::<NumpyArray>() {
            let items = match array.tolist() {
                Value::List(items) => items,
                other => {
                    return Err(PyError::type_error(format!(
                        "'{}' object is not iterable",
                        other.type_name()
                    )));
                }
            };
            let items = items
                .into_iter()
                .map(|item| match item {
                    Value::Float(x) if x.is_nan() => Value::None,
                    other => other,
                })
                .collect();
            return Ok((Value::List(items), true));
        }
        if let Some(scalar) = ext.0.as_any().downcast_ref::<NumpyScalar>() {
            return Ok((scalar.item(), true));
        }
    }
    Ok((obj.clone(), false))
}

/// `NumpyEncoder().default(obj)`.
///
/// # Errors
///
/// The errors of [`convert_numpy`]; `TypeError: Object of type ... is not JSON
/// serializable` for an object it does not convert.
pub fn numpy_default(obj: &Value) -> PyResult<Value> {
    let (converted, done) = convert_numpy(obj)?;
    if done {
        return Ok(converted);
    }
    pyjson::default_raise(obj)
}

/// `NumpyEncoder.dumps(data)`: `json.dumps(data, cls=NumpyEncoder)`.
///
/// # Errors
///
/// The errors of [`numpy_default`] and of [`pyjson::dumps`].
pub fn dumps(data: &Value) -> PyResult<String> {
    let options = pyjson::DumpsOptions {
        default: pyjson::JsonDefault::Function(&numpy_default),
        ..pyjson::DumpsOptions::default()
    };
    pyjson::dumps(data, &options)
}
