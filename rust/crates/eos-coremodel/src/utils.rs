//! `akkudoktoreos/utils/utils.py`: `NumpyEncoder`, the JSON encoder that writes numpy
//! arrays and scalars.
//!
//! The numpy objects are [`NumpyArray`] and [`NumpyScalar`], values of the extension point
//! of `eos-pydantic` ([`Value::Ext`]), so that they stand in dicts and lists as in Python.
//! Their `repr` and `str` (numpy's array printing) are not ported: no function here
//! writes them.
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
        UNPORTED_REPR.to_owned()
    }

    fn str(&self) -> String {
        UNPORTED_REPR.to_owned()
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
