//! The values of a golden case and typed access to them.

use std::ops::Index;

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

/// How the elements of a numpy array lie in memory.
///
/// numpy computes sums and other reductions in the order of the memory, so the same values
/// give other bits in another layout (`rust/PORTING.md`). An array of a golden case always
/// holds its elements in the order of the indices; the layout says how the reference had
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Layout {
    /// C order: the last index runs fastest. One dimension and what numpy takes as both C
    /// and Fortran order (one column) are C order.
    #[default]
    C,
    /// Fortran order: the first index runs fastest, e.g. a transposed array.
    Fortran,
    /// Neither: a view that leaves elements out or goes backwards, e.g. `values[::2]` or a
    /// column `table[:, 3]`. Holds the distance of neighbours in bytes for each dimension.
    Strided(Vec<isize>),
}

impl Layout {
    /// Returns the layout as text for messages.
    fn describe(&self) -> String {
        match self {
            Self::C => "C order".to_owned(),
            Self::Fortran => "Fortran order".to_owned(),
            Self::Strided(strides) => format!("a strided layout (strides {strides:?})"),
        }
    }
}

/// A numpy array of a golden case: element type, shape, the elements as raw little-endian
/// bytes in the order of the indices (C order), the memory layout of the reference, and
/// whether the reference could not write to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Array {
    dtype: DType,
    shape: Vec<usize>,
    bytes: Vec<u8>,
    layout: Layout,
    read_only: bool,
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
                layout: Layout::C,
                read_only: false,
            }
        }

        #[doc = concat!("Returns the elements in C order, if the array holds ", $name, ".")]
        ///
        /// # Errors
        ///
        /// If the array has another element type (elements are never converted), or if the
        /// reference had it in another memory layout than C order, see
        /// [`Array::in_c_order`].
        pub fn $to(&self) -> Result<Vec<$type>, Error> {
            if self.dtype != $dtype {
                return Err(Error::kind(
                    concat!("an array of ", $name),
                    &format!("an array of {}", self.dtype.code()),
                ));
            }
            self.require_c_order()?;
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
    ///
    /// A bool array must hold the bytes 0 and 1 only: other bytes (a view over raw memory)
    /// have no bool they could be read as without losing them.
    pub fn from_bytes(dtype: DType, shape: &[usize], bytes: Vec<u8>) -> Result<Self, Error> {
        let expected = elements(shape).and_then(|count| count.checked_mul(dtype.size()));
        if expected != Some(bytes.len()) {
            return Err(Error::Value(format!(
                "an array of shape {shape:?} and type {} cannot have {} bytes",
                dtype.code(),
                bytes.len()
            )));
        }
        if dtype == DType::Bool
            && let Some(byte) = bytes.iter().find(|&&byte| byte > 1)
        {
            return Err(Error::Value(format!(
                "a bool array holds the byte 0x{byte:02x}, which is neither false nor true"
            )));
        }
        Ok(Self {
            dtype,
            shape: shape.to_vec(),
            bytes,
            layout: Layout::C,
            read_only: false,
        })
    }

    /// Returns the memory layout the array had in the reference.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Returns the array with another memory layout. The elements stay in the order of the
    /// indices.
    #[must_use]
    pub fn with_layout(mut self, layout: Layout) -> Self {
        self.layout = layout;
        self
    }

    /// Returns the distance in bytes of neighbouring elements in memory for each
    /// dimension.
    ///
    /// For a strided layout these are the recorded strides, numpy's own. For C and Fortran
    /// order they are computed from the shape and the element size, because a case holds
    /// none: the stride of a dimension is the size of an element times the lengths of the
    /// dimensions after it (C) or before it (Fortran), and an array without elements has
    /// zeros. numpy's `strides` of the reference can be others where no element is reached
    /// by them: for `a = np.arange(6.).reshape(2, 3)`, `a[:0]` has `(24, 8)` in numpy and
    /// `[0, 0]` here, and `a[:, None, :]` has `(24, 0, 8)` in numpy and `[24, 24, 8]` here.
    /// Which elements two arrays share is the same with both. A port that reads the stride
    /// of a dimension of the length 0 or 1 cannot take it from here.
    #[must_use]
    pub fn strides(&self) -> Vec<isize> {
        if let Layout::Strided(recorded) = &self.layout {
            return recorded.clone();
        }
        let mut strides = vec![0_isize; self.shape.len()];
        if self.shape.contains(&0) {
            // A new array without elements has the strides 0 in numpy (`np.zeros((3, 0))`);
            // an empty view keeps those of its base, which the case does not hold.
            return strides;
        }
        let mut order: Vec<usize> = (0..self.shape.len()).collect();
        if self.layout == Layout::C {
            order.reverse();
        }
        let mut step = isize::try_from(self.dtype.size()).expect("at most 8 bytes");
        for dimension in order {
            strides[dimension] = step;
            let length = isize::try_from(self.shape[dimension]).unwrap_or(isize::MAX);
            step = step.saturating_mul(length);
        }
        strides
    }

    /// Returns whether the reference could not write to the array (numpy's
    /// `flags.writeable` was false), e.g. the result of `np.broadcast_to`.
    ///
    /// A function that writes to such an array raises in the reference.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Returns the array marked as one the reference could not write to.
    #[must_use]
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Returns the array with the memory layout and the read-only mark of a recorded
    /// array.
    ///
    /// The comparisons take an array in another layout, or a writeable one for a read-only
    /// one, as a difference: what a caller does with the result depends on both. A port
    /// whose result has no layout of its own (a `Vec`, an [`NdArray`]) states with this
    /// call that the caller of the Rust function gets what the caller of the Python
    /// function got: say in the test why.
    #[must_use]
    pub fn as_recorded(mut self, recorded: &Self) -> Self {
        self.layout.clone_from(&recorded.layout);
        self.read_only = recorded.read_only;
        self
    }

    /// Returns the array as one in C order: the same elements at the same indices.
    ///
    /// The typed readers refuse an array that the reference had in Fortran order or as a
    /// strided view, because numpy reduces such an array in another order than the same
    /// values in C order ([`eos_numeric::np::sum_axis0`], [`eos_numeric::np::max_strided`]).
    /// Call this once the replay accounts for the layout, or where it does not matter
    /// (element-wise code).
    #[must_use]
    pub fn in_c_order(&self) -> Self {
        self.clone().with_layout(Layout::C)
    }

    /// Returns an error unless the reference had the array in C order.
    fn require_c_order(&self) -> Result<(), Error> {
        if self.layout == Layout::C {
            return Ok(());
        }
        Err(Error::Value(format!(
            "the reference had this array in {}: numpy reduces it in another order than an \
             array in C order (rust/PORTING.md). Look at `Array::layout` and read the elements \
             with `Array::in_c_order`",
            self.layout.describe()
        )))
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
            layout: Layout::C,
            read_only: false,
        }
    }

    /// Returns the elements in C order, if the array holds bools.
    ///
    /// # Errors
    ///
    /// If the array has another element type, or another memory layout than C order.
    pub fn to_bool(&self) -> Result<Vec<bool>, Error> {
        if self.dtype != DType::Bool {
            return Err(Error::kind(
                "an array of bool",
                &format!("an array of {}", self.dtype.code()),
            ));
        }
        self.require_c_order()?;
        Ok(self.bytes.iter().map(|&byte| byte != 0).collect())
    }

    typed_access!(from_f64, to_f64, to_ndarray_f64, f64, DType::F64, "float64");
    typed_access!(from_f32, to_f32, to_ndarray_f32, f32, DType::F32, "float32");
    typed_access!(from_i64, to_i64, to_ndarray_i64, i64, DType::I64, "int64");
    typed_access!(from_i32, to_i32, to_ndarray_i32, i32, DType::I32, "int32");
    typed_access!(from_i8, to_i8, to_ndarray_i8, i8, DType::I8, "int8");
    typed_access!(from_u8, to_u8, to_ndarray_u8, u8, DType::U8, "uint8");
    typed_access!(from_u64, to_u64, to_ndarray_u64, u64, DType::U64, "uint64");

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

    /// Returns the element type, the shape and, unless it is a writeable array in C order,
    /// the layout and the read-only mark as text.
    pub(crate) fn describe(&self) -> String {
        let layout = match &self.layout {
            Layout::C => String::new(),
            other => format!(" in {}", other.describe()),
        };
        let access = if self.read_only { ", read-only" } else { "" };
        format!(
            "an array of {} with shape {:?}{layout}{access}",
            self.dtype.code(),
            self.shape
        )
    }

    /// Returns the layout and the read-only mark as text, for a difference of them.
    pub(crate) fn describe_memory(&self) -> String {
        let access = if self.read_only {
            "read-only"
        } else {
            "writeable"
        };
        format!("an array in {}, {access}", self.layout.describe())
    }

    /// Returns the single element of an array without dimensions as text.
    pub(crate) fn describe_scalar(&self) -> String {
        let bytes = self.element(0);
        match self.dtype {
            DType::F64 => format!(
                "{:?}",
                f64::from_le_bytes(bytes.try_into().expect("8 bytes"))
            ),
            DType::F32 => format!(
                "{:?}",
                f32::from_le_bytes(bytes.try_into().expect("4 bytes"))
            ),
            DType::Bool => (bytes[0] != 0).to_string(),
            DType::U8 | DType::U16 | DType::U32 | DType::U64 => {
                let mut wide = [0_u8; 8];
                wide[..bytes.len()].copy_from_slice(bytes);
                u64::from_le_bytes(wide).to_string()
            }
            DType::I8 | DType::I16 | DType::I32 | DType::I64 => {
                let mut wide = [if bytes[bytes.len() - 1] >= 0x80 {
                    0xff
                } else {
                    0
                }; 8];
                wide[..bytes.len()].copy_from_slice(bytes);
                i64::from_le_bytes(wide).to_string()
            }
        }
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

/// The entries of a Python dict or the fields of a dataclass, in their order.
///
/// The order of a dict is part of the behavior of the reference (iteration, the JSON of a
/// response), so two maps with the same entries in another order are not equal.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Map {
    entries: Vec<(String, Value)>,
}

impl Map {
    /// Returns a map without entries.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an entry at the end, or replaces the value of an entry that exists (which
    /// keeps its position, like in a Python dict). Returns the replaced value.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) -> Option<Value> {
        let (key, value) = (key.into(), value.into());
        match self.entries.iter_mut().find(|(name, _)| *name == key) {
            Some((_, old)) => Some(std::mem::replace(old, value)),
            None => {
                self.entries.push((key, value));
                None
            }
        }
    }

    /// Returns the value of a key, `None` if the map has no such entry.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find_map(|(name, value)| (name == key).then_some(value))
    }

    /// Returns whether the map has an entry with the key.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Returns the keys in their order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &String> + Clone {
        self.entries.iter().map(|(key, _)| key)
    }

    /// Returns the values in the order of their keys.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &Value> + Clone {
        self.entries.iter().map(|(_, value)| value)
    }

    /// Returns the entries in their order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&String, &Value)> + Clone {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    /// Returns the number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the map has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Map {
    /// Collects entries in their order. A key that comes twice keeps its first position
    /// and its last value, like in a Python dict.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut map = Self::new();
        for (key, value) in entries {
            map.insert(key, value);
        }
        map
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a String, &'a Value);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (String, Value)>,
        fn(&'a (String, Value)) -> (&'a String, &'a Value),
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn entry(entry: &(String, Value)) -> (&String, &Value) {
            (&entry.0, &entry.1)
        }
        self.entries.iter().map(entry)
    }
}

impl Index<&str> for Map {
    type Output = Value;

    /// Returns the value of a key.
    ///
    /// # Panics
    ///
    /// If the map has no such entry.
    fn index(&self, key: &str) -> &Value {
        self.get(key)
            .unwrap_or_else(|| panic!("the dict has no entry {key:?}"))
    }
}

/// A value of a golden case: an argument, a result or a part of one.
///
/// The kinds follow the Python values: an int is not a float, a list is not an array, a
/// numpy scalar is not a Python number. The `as_*` readers return an error for another
/// kind and never convert.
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
    /// A numpy scalar (`np.float64`, `np.int64`, `np.bool_`, ...): an array without
    /// dimensions that holds its type and its bits.
    ///
    /// It is not a Python number: `np.float64(1.0) / np.float64(0.0)` is infinity where
    /// `1.0 / 0.0` raises, and `**`, `round()` and `sum()` compute other bits.
    NumpyScalar(Array),
    /// A Python `list` or `tuple`.
    List(Vec<Value>),
    /// A Python `dict` with string keys, or a dataclass, with its entries in their order.
    Map(Map),
}

impl Value {
    /// Returns a map value of the given entries in their order, for comparing with a
    /// recorded dict. The order must be that of the Python dict.
    #[must_use]
    pub fn map<K: Into<String>, V: Into<Value>>(entries: impl IntoIterator<Item = (K, V)>) -> Self {
        Self::Map(entries.into_iter().collect())
    }

    /// Returns a numpy `float64` scalar, for comparing with a recorded one.
    #[must_use]
    pub fn np_f64(value: f64) -> Self {
        Self::NumpyScalar(Array::from_f64(&[], &[value]))
    }

    /// Returns a numpy `float32` scalar, for comparing with a recorded one.
    #[must_use]
    pub fn np_f32(value: f32) -> Self {
        Self::NumpyScalar(Array::from_f32(&[], &[value]))
    }

    /// Returns a numpy `int64` scalar, for comparing with a recorded one.
    #[must_use]
    pub fn np_i64(value: i64) -> Self {
        Self::NumpyScalar(Array::from_i64(&[], &[value]))
    }

    /// Returns a numpy `uint64` scalar, for comparing with a recorded one (the sum of a
    /// `uint8` array).
    #[must_use]
    pub fn np_u64(value: u64) -> Self {
        Self::NumpyScalar(Array::from_u64(&[], &[value]))
    }

    /// Returns a numpy `int32` scalar, for comparing with a recorded one.
    #[must_use]
    pub fn np_i32(value: i32) -> Self {
        Self::NumpyScalar(Array::from_i32(&[], &[value]))
    }

    /// Returns a numpy `bool` scalar, for comparing with a recorded one.
    #[must_use]
    pub fn np_bool(value: bool) -> Self {
        Self::NumpyScalar(Array::from_bool(&[], &[value]))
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
            Self::Array(array) => array.describe(),
            Self::NumpyScalar(scalar) => format!(
                "numpy scalar {} of type {}",
                scalar.describe_scalar(),
                scalar.dtype.code()
            ),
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
    /// If the value is not a Python float. An int is not a float, and neither is a numpy
    /// scalar ([`Value::as_np_f64`]).
    pub fn as_f64(&self) -> Result<f64, Error> {
        match self {
            Self::Float(value) => Ok(*value),
            other => Err(Error::kind("a float", &other.describe())),
        }
    }

    /// Returns the numpy scalar as an array without dimensions.
    ///
    /// # Errors
    ///
    /// If the value is not a numpy scalar.
    pub fn as_numpy_scalar(&self) -> Result<&Array, Error> {
        match self {
            Self::NumpyScalar(scalar) => Ok(scalar),
            other => Err(Error::kind("a numpy scalar", &other.describe())),
        }
    }

    /// Returns the value of a numpy `float64` scalar.
    ///
    /// # Errors
    ///
    /// If the value is not a numpy scalar of that type. A Python float is not one.
    pub fn as_np_f64(&self) -> Result<f64, Error> {
        Ok(self.as_numpy_scalar()?.to_f64()?[0])
    }

    /// Returns the value of a numpy `int64` scalar.
    ///
    /// # Errors
    ///
    /// If the value is not a numpy scalar of that type. A Python int is not one.
    pub fn as_np_i64(&self) -> Result<i64, Error> {
        Ok(self.as_numpy_scalar()?.to_i64()?[0])
    }

    /// Returns the value of a numpy `bool` scalar.
    ///
    /// # Errors
    ///
    /// If the value is not a numpy scalar of that type. A Python bool is not one.
    pub fn as_np_bool(&self) -> Result<bool, Error> {
        Ok(self.as_numpy_scalar()?.to_bool()?[0])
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
    pub fn as_map(&self) -> Result<&Map, Error> {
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
    /// If the value is not an array of float64, or one that the reference had in another
    /// memory layout than C order ([`Array::in_c_order`]).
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

impl From<Map> for Value {
    fn from(map: Map) -> Self {
        Self::Map(map)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Str(value)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_keeps_the_order_of_its_entries() {
        let mut map: Map = [("b", 1_i64), ("a", 2)].into_iter().collect();
        assert_eq!(map.keys().collect::<Vec<_>>(), ["b", "a"]);
        // A replaced entry keeps its position, a new one goes to the end.
        assert_eq!(map.insert("b", 3_i64), Some(Value::Int(1)));
        assert_eq!(map.insert("c", 4_i64), None);
        let entries: Vec<(&str, i64)> = map
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_i64().unwrap()))
            .collect();
        assert_eq!(entries, [("b", 3), ("a", 2), ("c", 4)]);
        assert_eq!((map.len(), map.contains_key("a")), (3, true));
        assert_eq!(map["a"], Value::Int(2));
        assert!(map.get("d").is_none());
        // Maps with the same entries in another order are not equal.
        let other: Map = [("a", 2_i64), ("b", 3), ("c", 4)].into_iter().collect();
        assert_ne!(map, other);
    }

    #[test]
    fn a_numpy_scalar_is_read_with_its_own_readers() {
        assert_eq!(Value::np_f64(1.5).as_np_f64().unwrap(), 1.5);
        assert_eq!(Value::np_i64(-2).as_np_i64().unwrap(), -2);
        assert!(Value::np_bool(true).as_np_bool().unwrap());
        assert!(Value::np_f64(1.5).as_f64().is_err());
        assert!(Value::Float(1.5).as_np_f64().is_err());
        assert!(Value::np_f32(1.5).as_np_f64().is_err());
        assert!(Value::np_i32(1).as_np_i64().is_err());
        assert_eq!(
            Value::np_f32(1.5).describe(),
            "numpy scalar 1.5 of type <f4"
        );
    }

    #[test]
    fn an_array_that_is_not_in_c_order_says_so() {
        let array = Array::from_f64(&[2, 2], &[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(array.layout(), &Layout::C);
        let fortran = array.clone().with_layout(Layout::Fortran);
        let error = fortran.to_f64().unwrap_err().to_string();
        assert!(error.contains("Fortran order"), "{error}");
        assert!(fortran.to_ndarray_f64().is_err());
        assert_eq!(fortran.in_c_order(), array);
        let view = array.with_layout(Layout::Strided(vec![32, 16]));
        let error = Value::from(view).to_f64s().unwrap_err().to_string();
        assert!(error.contains("strides [32, 16]"), "{error}");
    }

    #[test]
    fn the_strides_of_an_array_are_those_of_numpy() {
        let array = Array::from_f64(&[2, 3], &[0.0; 6]);
        assert_eq!(array.strides(), [24, 8]);
        assert_eq!(
            array.clone().with_layout(Layout::Fortran).strides(),
            [8, 16]
        );
        let view = array.with_layout(Layout::Strided(vec![-24, 16]));
        assert_eq!(view.strides(), [-24, 16]);
        assert_eq!(Array::from_i32(&[2, 3, 4], &[0; 24]).strides(), [48, 16, 4]);
        // np.zeros((3, 0)).strides is (0, 0), and a scalar has none.
        assert_eq!(Array::from_f64(&[3, 0], &[]).strides(), [0, 0]);
        assert_eq!(Array::from_f64(&[], &[1.0]).strides(), [0_isize; 0]);
    }

    #[test]
    fn a_read_only_array_keeps_its_mark() {
        let array = Array::from_f64(&[2], &[1.0, 2.0]).read_only();
        assert!(array.is_read_only());
        assert!(array.in_c_order().is_read_only());
        assert_eq!(array.to_f64().unwrap(), vec![1.0, 2.0]);
        assert_eq!(
            Value::from(array.clone()).describe(),
            "an array of <f8 with shape [2], read-only"
        );
        let recorded = Array::from_f64(&[2, 2], &[0.0; 4])
            .with_layout(Layout::Fortran)
            .read_only();
        let actual = Array::from_f64(&[2, 2], &[0.0; 4]).as_recorded(&recorded);
        assert_eq!(actual, recorded);
    }

    #[test]
    fn a_bool_array_holds_only_false_and_true() {
        assert!(Array::from_bytes(DType::Bool, &[2], vec![0, 1]).is_ok());
        let error = Array::from_bytes(DType::Bool, &[2], vec![2, 255]).unwrap_err();
        assert!(error.to_string().contains("0x02"), "{error}");
    }
}
