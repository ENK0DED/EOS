//! The numpy operations of the rate validators of `batterysettings.py`: `np.array(v,
//! dtype=float)` of a configuration value, `np.unique`, and the `re.split` of a text.

use eos_pydantic::value::{Int, Value};

/// numpy's limit of dimensions (`NPY_MAXDIMS` of numpy 2).
const MAX_DIMS: usize = 64;

/// An exception of numpy or of Python's `float()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayError {
    /// `ValueError(message)`: a text that is no number, an inhomogeneous shape.
    Value(String),
    /// `TypeError(message)`: a value that is no number and no text.
    Type(String),
    /// `OverflowError(message)`: an int too large for a float.
    Overflow(String),
}

impl ArrayError {
    /// The class name of the Python exception.
    #[must_use]
    pub fn class_name(&self) -> &'static str {
        match self {
            Self::Value(_) => "ValueError",
            Self::Type(_) => "TypeError",
            Self::Overflow(_) => "OverflowError",
        }
    }

    /// The message of the Python exception.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Value(message) | Self::Type(message) | Self::Overflow(message) => message,
        }
    }
}

/// A float64 array in C order.
#[derive(Debug, Clone, PartialEq)]
pub struct FloatArray {
    /// The shape.
    pub shape: Vec<usize>,
    /// The elements in C order.
    pub data: Vec<f64>,
}

impl FloatArray {
    /// `arr.ndim`.
    #[must_use]
    pub fn ndim(&self) -> usize {
        self.shape.len()
    }

    /// `arr.size`.
    #[must_use]
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// A one-dimensional array of the values.
    #[must_use]
    pub fn from_vec(data: Vec<f64>) -> Self {
        Self {
            shape: vec![data.len()],
            data,
        }
    }
}

fn is_sequence(value: &Value) -> bool {
    matches!(value, Value::List(_) | Value::Tuple(_))
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::List(items) | Value::Tuple(items) => items,
        _ => &[],
    }
}

/// `float(x)` of Python for a text.
///
/// # Errors
///
/// `ValueError("could not convert string to float: '...'")`.
pub fn py_float_str(text: &str) -> Result<f64, ArrayError> {
    eos_pvlib::pystr::float(text).map_err(|error| ArrayError::Value(error.to_string()))
}

/// `float(x)` as numpy converts an element to float64: `None` is NaN, a bool 0 or 1, an int
/// rounded to the nearest float, a text or bytes parsed as Python's `float()` parses them.
///
/// # Errors
///
/// The exception of Python's `float()`.
pub fn element_to_float(value: &Value) -> Result<f64, ArrayError> {
    match value {
        Value::None => Ok(f64::NAN),
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(int) => int_to_float(int),
        Value::Float(float) => Ok(*float),
        Value::Str(text) => py_float_str(text),
        Value::Bytes(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) if text.is_ascii() => eos_pvlib::pystr::float(text).map_err(|_| {
                ArrayError::Value(format!(
                    "could not convert string to float: {}",
                    eos_pydantic::value::bytes_repr(bytes)
                ))
            }),
            _ => Err(ArrayError::Value(format!(
                "could not convert string to float: {}",
                eos_pydantic::value::bytes_repr(bytes)
            ))),
        },
        other => Err(ArrayError::Type(format!(
            "float() argument must be a string or a real number, not '{}'",
            other.type_name()
        ))),
    }
}

/// `float(int)`: the nearest float.
///
/// # Errors
///
/// `OverflowError("int too large to convert to float")`.
pub fn int_to_float(int: &Int) -> Result<f64, ArrayError> {
    int.to_f64()
        .ok_or_else(|| ArrayError::Overflow("int too large to convert to float".into()))
}

/// The end of numpy's shape discovery.
enum Discovered {
    /// The elements are reached: the shape is complete.
    Regular,
    /// A scalar next to a sequence, or sequences of different lengths, below the shape.
    Ragged,
    /// Sequences remain after `MAX_DIMS` dimensions.
    TooDeep,
}

/// numpy's shape discovery (`PyArray_DiscoverDTypeAndShape`): the shape of nested lists and
/// tuples, level by level, and how it ends. Raggedness found above the limit of dimensions
/// wins; a sequence that remains at the limit is too deep, whatever lies next to it.
fn discover_shape(value: &Value) -> (Vec<usize>, Discovered) {
    let mut shape: Vec<usize> = Vec::new();
    let mut level: Vec<&Value> = vec![value];
    loop {
        let sequences = level.iter().filter(|value| is_sequence(value)).count();
        if sequences == 0 {
            return (shape, Discovered::Regular);
        }
        if shape.len() == MAX_DIMS {
            return (shape, Discovered::TooDeep);
        }
        if sequences != level.len() {
            return (shape, Discovered::Ragged);
        }
        let length = items(level[0]).len();
        if level.iter().any(|value| items(value).len() != length) {
            return (shape, Discovered::Ragged);
        }
        shape.push(length);
        level = level.iter().flat_map(|value| items(value).iter()).collect();
    }
}

fn shape_repr(shape: &[usize]) -> String {
    match shape {
        [single] => format!("({single},)"),
        _ => format!(
            "({})",
            shape
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `np.array(value, dtype=float)`.
///
/// Lists and tuples are sequences, a one-dimensional array ([`crate::numpyprint::NdArrayObject`])
/// is copied, every other value an element (`set`, `dict` and model instances raise the
/// `TypeError` of `float()`). The shape is discovered first, then the
/// elements are converted in C order.
///
/// # Errors
///
/// `ValueError` for an inhomogeneous shape, more than 64 dimensions or a text that is no
/// number, `TypeError` for an element that is no number, `OverflowError` for an int beyond
/// the floats.
pub fn array_f64(value: &Value) -> Result<FloatArray, ArrayError> {
    if let Value::Ext(ext) = value
        && let Some(array) = ext
            .0
            .as_any()
            .downcast_ref::<crate::numpyprint::NdArrayObject>()
    {
        return Ok(FloatArray::from_vec(array.0.clone()));
    }
    let (shape, discovered) = discover_shape(value);
    match discovered {
        Discovered::Regular => {}
        Discovered::Ragged => {
            return Err(ArrayError::Value(format!(
                "setting an array element with a sequence. The requested array has an \
                 inhomogeneous shape after {} dimensions. The detected shape was {} + \
                 inhomogeneous part.",
                shape.len(),
                shape_repr(&shape)
            )));
        }
        Discovered::TooDeep => {
            return Err(ArrayError::Value(format!(
                "setting an array element with a sequence. The requested array would exceed \
                 the maximum number of dimension of {MAX_DIMS}."
            )));
        }
    }
    let mut level: Vec<&Value> = vec![value];
    for _ in 0..shape.len() {
        level = level.iter().flat_map(|value| items(value).iter()).collect();
    }
    let data = level
        .into_iter()
        .map(element_to_float)
        .collect::<Result<Vec<f64>, ArrayError>>()?;
    Ok(FloatArray { shape, data })
}

/// `np.isfinite(arr).all()`.
#[must_use]
pub fn all_finite(array: &FloatArray) -> bool {
    array.data.iter().all(|value| value.is_finite())
}

/// `np.unique(arr)` of a float64 array: the elements flattened and sorted by numpy's sort
/// ([`crate::numpysort::sort`]), then the first of each run of equal values (all NaNs as
/// one, `equal_nan=True`). Of `0.0` and `-0.0` the one the sort puts first stays.
#[must_use]
pub fn unique(array: &FloatArray) -> Vec<f64> {
    let mut values = array.data.clone();
    crate::numpysort::sort(&mut values);
    let mut result: Vec<f64> = Vec::with_capacity(values.len());
    for value in values {
        match result.last() {
            Some(last) if *last == value || (last.is_nan() && value.is_nan()) => {}
            _ => result.push(value),
        }
    }
    result
}

/// `re.split(r"[,\s]+", text.strip("[]"))`, without the empty parts (`if x`).
#[must_use]
pub fn split_numbers(text: &str) -> Vec<&str> {
    text.trim_matches(|c| c == '[' || c == ']')
        .split(|c: char| c == ',' || is_regex_space(c))
        .filter(|part| !part.is_empty())
        .collect()
}

/// `\s` of Python's `re` for a str pattern: the characters for which `str.isspace()` is
/// true.
fn is_regex_space(character: char) -> bool {
    eos_pvlib::pystr::is_python_space(character)
}

/// `np.array([float(x) for x in numbers if x])` of the text form of a rate list, with the
/// given `dtype` or without (the same for a list of floats).
///
/// # Errors
///
/// The `ValueError` of `float()` for a part that is no number.
pub fn array_of_text(text: &str) -> Result<FloatArray, ArrayError> {
    let data = split_numbers(text)
        .into_iter()
        .map(py_float_str)
        .collect::<Result<Vec<f64>, ArrayError>>()?;
    Ok(FloatArray::from_vec(data))
}
