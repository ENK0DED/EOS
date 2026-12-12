//! The values of a golden case and typed access to them.

use std::collections::BTreeMap;

use eos_numeric::NdArray;

use crate::Error;

/// The element type of an array, named like numpy names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DType {
    /// `|b1`, numpy `bool`.
    Bool,
    /// `|i1`, numpy `int8`.
    I8,
    /// `|u1`, numpy `uint8`.
    U8,
    /// `<i2`, numpy `int16`.
    I16,
    /// `<u2`, numpy `uint16`.
    U16,
    /// `<i4`, numpy `int32`.
    I32,
    /// `<u4`, numpy `uint32`.
    U32,
    /// `<i8`, numpy `int64`.
    I64,
    /// `<u8`, numpy `uint64`.
    U64,
    /// `<f4`, numpy `float32`.
    F32,
    /// `<f8`, numpy `float64`.
    F64,
}

impl DType {
    const ALL: [Self; 11] = [
        Self::Bool,
        Self::I8,
        Self::U8,
        Self::I16,
        Self::U16,
        Self::I32,
        Self::U32,
        Self::I64,
        Self::U64,
        Self::F32,
        Self::F64,
    ];

    /// Returns the numpy type string, e.g. `<f8`.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Bool => "|b1",
            Self::I8 => "|i1",
            Self::U8 => "|u1",
            Self::I16 => "<i2",
            Self::U16 => "<u2",
            Self::I32 => "<i4",
            Self::U32 => "<u4",
            Self::I64 => "<i8",
            Self::U64 => "<u8",
            Self::F32 => "<f4",
            Self::F64 => "<f8",
        }
    }

    /// Returns the element type of a numpy type string.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dtype| dtype.code() == code)
    }

    /// Returns the number of bytes of one element.
    #[must_use]
    pub fn size(self) -> usize {
        match self {
            Self::Bool | Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::I64 | Self::U64 | Self::F64 => 8,
        }
    }
}

/// A numpy array of a golden case: element type, shape and the elements as raw
/// little-endian bytes in C order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Array {
    dtype: DType,
    shape: Vec<usize>,
    bytes: Vec<u8>,
}

/// Returns the number of elements of a shape, `None` if it does not fit.
fn elements(shape: &[usize]) -> Option<usize> {
    shape
        .iter()
        .try_fold(1_usize, |product, &n| product.checked_mul(n))
}

/// Implements a constructor from elements and a typed reader for one element type.
macro_rules! typed_access {
    ($from:ident, $to:ident, $to_ndarray:ident, $type:ty, $dtype:expr, $name:literal) => {
        #[doc = concat!("Returns the array of the given shape over ", $name, " elements in C order.")]
        ///
        /// # Panics
        ///
        /// If the shape does not have as many elements as `values`.
        #[must_use]
        pub fn $from(shape: &[usize], values: &[$type]) -> Self {
            assert!(
                elements(shape) == Some(values.len()),
                "shape {shape:?} does not hold {} elements",
                values.len()
            );
            let bytes = values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            Self {
                dtype: $dtype,
                shape: shape.to_vec(),
                bytes,
            }
        }

        #[doc = concat!("Returns the elements in C order, if the array holds ", $name, ".")]
        ///
        /// # Errors
        ///
        /// If the array has another element type. Elements are never converted.
        pub fn $to(&self) -> Result<Vec<$type>, Error> {
            if self.dtype != $dtype {
                return Err(Error::kind(
                    concat!("an array of ", $name),
                    &format!("an array of {}", self.dtype.code()),
                ));
            }
            const SIZE: usize = std::mem::size_of::<$type>();
            Ok(self
                .bytes
                .chunks_exact(SIZE)
                .map(|chunk| <$type>::from_le_bytes(chunk.try_into().expect("chunk of SIZE")))
                .collect())
        }

        #[doc = concat!("Returns the array with its shape, if it holds ", $name, ".")]
        ///
        /// # Errors
        ///
        /// If the array has another element type.
        pub fn $to_ndarray(&self) -> Result<NdArray<$type>, Error> {
            let values = self.$to()?;
            Ok(NdArray::from_vec(&self.shape, values).expect("the shape was checked on creation"))
        }
    };
}

impl Array {
    /// Returns the array over raw little-endian bytes in C order.
    ///
    /// # Errors
    ///
    /// If the bytes are not the elements of the shape.
    pub fn from_bytes(dtype: DType, shape: &[usize], bytes: Vec<u8>) -> Result<Self, Error> {
        let expected = elements(shape).and_then(|count| count.checked_mul(dtype.size()));
        if expected != Some(bytes.len()) {
            return Err(Error::Value(format!(
                "an array of shape {shape:?} and type {} cannot have {} bytes",
                dtype.code(),
                bytes.len()
            )));
        }
        Ok(Self {
            dtype,
            shape: shape.to_vec(),
            bytes,
        })
    }

    /// Returns the array of the given shape over bool elements in C order.
    ///
    /// # Panics
    ///
    /// If the shape does not have as many elements as `values`.
    #[must_use]
    pub fn from_bool(shape: &[usize], values: &[bool]) -> Self {
        assert!(
            elements(shape) == Some(values.len()),
            "shape {shape:?} does not hold {} elements",
            values.len()
        );
        let bytes = values.iter().map(|&value| u8::from(value)).collect();
        Self {
            dtype: DType::Bool,
            shape: shape.to_vec(),
            bytes,
        }
    }

    /// Returns the elements in C order, if the array holds bools.
    ///
    /// # Errors
    ///
    /// If the array has another element type.
    pub fn to_bool(&self) -> Result<Vec<bool>, Error> {
        if self.dtype != DType::Bool {
            return Err(Error::kind(
                "an array of bool",
                &format!("an array of {}", self.dtype.code()),
            ));
        }
        Ok(self.bytes.iter().map(|&byte| byte != 0).collect())
    }

    typed_access!(from_f64, to_f64, to_ndarray_f64, f64, DType::F64, "float64");
    typed_access!(from_f32, to_f32, to_ndarray_f32, f32, DType::F32, "float32");
    typed_access!(from_i64, to_i64, to_ndarray_i64, i64, DType::I64, "int64");
    typed_access!(from_i32, to_i32, to_ndarray_i32, i32, DType::I32, "int32");
    typed_access!(from_u8, to_u8, to_ndarray_u8, u8, DType::U8, "uint8");

    /// Returns the element type.
    #[must_use]
    pub fn dtype(&self) -> DType {
        self.dtype
    }

    /// Returns the length of each dimension.
    #[must_use]
    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    /// Returns the number of elements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len() / self.dtype.size()
    }

    /// Returns whether the array has no elements.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Returns the bytes of the element at a position of the C order.
    pub(crate) fn element(&self, position: usize) -> &[u8] {
        let size = self.dtype.size();
        &self.bytes[position * size..(position + 1) * size]
    }
}

impl From<&NdArray<f64>> for Array {
    fn from(array: &NdArray<f64>) -> Self {
        Self::from_f64(array.shape(), array.as_slice())
    }
}

impl From<&NdArray<i64>> for Array {
    fn from(array: &NdArray<i64>) -> Self {
        Self::from_i64(array.shape(), array.as_slice())
    }
}

impl From<&NdArray<bool>> for Array {
    fn from(array: &NdArray<bool>) -> Self {
        Self::from_bool(array.shape(), array.as_slice())
    }
}

/// A value of a golden case: an argument, a result or a part of one.
///
/// The kinds follow the Python values: an int is not a float, a list is not an array.
/// The `as_*` readers return an error for another kind and never convert.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Python `None`.
    Null,
    /// A Python `bool`.
    Bool(bool),
    /// A Python `int` (64 bit).
    Int(i64),
    /// A Python `float`, with its exact bits.
    Float(f64),
    /// A Python `str`.
    Str(String),
    /// Python `bytes`.
    Bytes(Vec<u8>),
    /// A numpy array.
    Array(Array),
    /// A Python `list` or `tuple`.
    List(Vec<Value>),
    /// A Python `dict` with string keys, or a dataclass.
    Map(BTreeMap<String, Value>),
}

impl Value {
    /// Returns a map value of the given entries, for comparing with a recorded dict.
    #[must_use]
    pub fn map<K: Into<String>, V: Into<Value>>(entries: impl IntoIterator<Item = (K, V)>) -> Self {
        Self::Map(
            entries
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }

    /// Returns a list value of the given items, for comparing with a recorded list or tuple.
    #[must_use]
    pub fn list<V: Into<Value>>(items: impl IntoIterator<Item = V>) -> Self {
        Self::List(items.into_iter().map(Into::into).collect())
    }

    /// Returns the kind of the value with a short form of its content, for messages.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Null => "None".to_owned(),
            Self::Bool(value) => format!("bool {value}"),
            Self::Int(value) => format!("int {value}"),
            Self::Float(value) => format!("float {value:?}"),
            Self::Str(value) => format!("str {value:?}"),
            Self::Bytes(value) => format!("bytes of length {}", value.len()),
            Self::Array(array) => {
                format!(
                    "an array of {} with shape {:?}",
                    array.dtype.code(),
                    array.shape
                )
            }
            Self::List(items) => format!("a list of length {}", items.len()),
            Self::Map(entries) => format!("a dict of {} entries", entries.len()),
        }
    }

    /// Returns whether the value is Python `None`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Returns the float.
    ///
    /// # Errors
    ///
    /// If the value is not a float. An int is not a float.
    pub fn as_f64(&self) -> Result<f64, Error> {
        match self {
            Self::Float(value) => Ok(*value),
            other => Err(Error::kind("a float", &other.describe())),
        }
    }

    /// Returns the int.
    ///
    /// # Errors
    ///
    /// If the value is not an int.
    pub fn as_i64(&self) -> Result<i64, Error> {
        match self {
            Self::Int(value) => Ok(*value),
            other => Err(Error::kind("an int", &other.describe())),
        }
    }

    /// Returns the int as an index or a count.
    ///
    /// # Errors
    ///
    /// If the value is not an int or is negative.
    pub fn as_usize(&self) -> Result<usize, Error> {
        usize::try_from(self.as_i64()?)
            .map_err(|_| Error::kind("an int that is not negative", &self.describe()))
    }

    /// Returns the bool.
    ///
    /// # Errors
    ///
    /// If the value is not a bool.
    pub fn as_bool(&self) -> Result<bool, Error> {
        match self {
            Self::Bool(value) => Ok(*value),
            other => Err(Error::kind("a bool", &other.describe())),
        }
    }

    /// Returns the string.
    ///
    /// # Errors
    ///
    /// If the value is not a string.
    pub fn as_str(&self) -> Result<&str, Error> {
        match self {
            Self::Str(value) => Ok(value),
            other => Err(Error::kind("a str", &other.describe())),
        }
    }

    /// Returns the bytes.
    ///
    /// # Errors
    ///
    /// If the value is not bytes.
    pub fn as_bytes(&self) -> Result<&[u8], Error> {
        match self {
            Self::Bytes(value) => Ok(value),
            other => Err(Error::kind("bytes", &other.describe())),
        }
    }

    /// Returns the array.
    ///
    /// # Errors
    ///
    /// If the value is not an array. A list is not an array.
    pub fn as_array(&self) -> Result<&Array, Error> {
        match self {
            Self::Array(array) => Ok(array),
            other => Err(Error::kind("an array", &other.describe())),
        }
    }

    /// Returns the items of the list or tuple.
    ///
    /// # Errors
    ///
    /// If the value is not a list.
    pub fn as_list(&self) -> Result<&[Value], Error> {
        match self {
            Self::List(items) => Ok(items),
            other => Err(Error::kind("a list", &other.describe())),
        }
    }

    /// Returns the entries of the dict or dataclass.
    ///
    /// # Errors
    ///
    /// If the value is not a dict.
    pub fn as_map(&self) -> Result<&BTreeMap<String, Value>, Error> {
        match self {
            Self::Map(entries) => Ok(entries),
            other => Err(Error::kind("a dict", &other.describe())),
        }
    }

    /// Returns the entry of a dict or the field of a dataclass.
    ///
    /// # Errors
    ///
    /// If the value is not a dict or has no such entry.
    pub fn get(&self, key: &str) -> Result<&Value, Error> {
        self.as_map()?
            .get(key)
            .ok_or_else(|| Error::Value(format!("the dict has no entry {key:?}")))
    }

    /// Returns the float, or `None` for Python `None`.
    ///
    /// # Errors
    ///
    /// If the value is neither a float nor `None`.
    pub fn as_optional_f64(&self) -> Result<Option<f64>, Error> {
        if self.is_null() {
            Ok(None)
        } else {
            self.as_f64().map(Some)
        }
    }

    /// Returns the int as an index or a count, or `None` for Python `None`.
    ///
    /// # Errors
    ///
    /// If the value is neither an int that is not negative nor `None`.
    pub fn as_optional_usize(&self) -> Result<Option<usize>, Error> {
        if self.is_null() {
            Ok(None)
        } else {
            self.as_usize().map(Some)
        }
    }

    /// Returns the elements of an array of float64 in C order.
    ///
    /// # Errors
    ///
    /// If the value is not an array of float64.
    pub fn to_f64s(&self) -> Result<Vec<f64>, Error> {
        self.as_array()?.to_f64()
    }

    /// Returns the elements of an array of int64 in C order.
    ///
    /// # Errors
    ///
    /// If the value is not an array of int64.
    pub fn to_i64s(&self) -> Result<Vec<i64>, Error> {
        self.as_array()?.to_i64()
    }

    /// Returns an array of float64 with its shape.
    ///
    /// # Errors
    ///
    /// If the value is not an array of float64.
    pub fn to_ndarray_f64(&self) -> Result<NdArray<f64>, Error> {
        self.as_array()?.to_ndarray_f64()
    }

    /// Returns an array of int64 with its shape.
    ///
    /// # Errors
    ///
    /// If the value is not an array of int64.
    pub fn to_ndarray_i64(&self) -> Result<NdArray<i64>, Error> {
        self.as_array()?.to_ndarray_i64()
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Str(value.to_owned())
    }
}

impl From<Array> for Value {
    fn from(array: Array) -> Self {
        Self::Array(array)
    }
}

/// A slice of floats is a one-dimensional array of float64.
impl From<&[f64]> for Value {
    fn from(values: &[f64]) -> Self {
        Self::Array(Array::from_f64(&[values.len()], values))
    }
}

/// A vector of floats is a one-dimensional array of float64.
impl From<Vec<f64>> for Value {
    fn from(values: Vec<f64>) -> Self {
        Self::from(values.as_slice())
    }
}

/// A slice of ints is a one-dimensional array of int64.
impl From<&[i64]> for Value {
    fn from(values: &[i64]) -> Self {
        Self::Array(Array::from_i64(&[values.len()], values))
    }
}

/// A vector of ints is a one-dimensional array of int64.
impl From<Vec<i64>> for Value {
    fn from(values: Vec<i64>) -> Self {
        Self::from(values.as_slice())
    }
}

impl From<&NdArray<f64>> for Value {
    fn from(array: &NdArray<f64>) -> Self {
        Self::Array(array.into())
    }
}

impl From<&NdArray<i64>> for Value {
    fn from(array: &NdArray<i64>) -> Self {
        Self::Array(array.into())
    }
}

impl From<&NdArray<bool>> for Value {
    fn from(array: &NdArray<bool>) -> Self {
        Self::Array(array.into())
    }
}
