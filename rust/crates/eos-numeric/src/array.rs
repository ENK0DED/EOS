//! A dense array of any number of dimensions, stored like a numpy array in C order.

use std::fmt;
use std::ops::{Index, IndexMut};

use crate::pyfmt::shape_repr;

/// The memory of one array above which the port does not create it: 2^35 bytes (32 GiB).
///
/// Whether Python gets that much depends on its machine and its settings (`MemoryError`,
/// an array whose pages are never touched, or the end of the process), so the outcome of
/// the reference does not follow from its input. The machine the golden cases come from
/// has 26 GB of memory and no swap.
pub const MEMORY_BOUND: u64 = 1 << 35;

/// Returns `_ArrayMemoryError._size_to_string(num_bytes)` of numpy: the size in binary
/// units with three significant digits, as the `MemoryError` of an array writes it
/// (`Unable to allocate 38.1 MiB for an array with ...`).
pub fn size_to_string(num_bytes: u64) -> String {
    const UNITS: [&str; 7] = ["bytes", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let bit_length = 64 - num_bytes.leading_zeros();
    let mut unit = (bit_length.saturating_sub(1).max(1) / 10) as usize;
    // Python's int / int is rounded once; so is the conversion here, the division by a
    // power of two is exact.
    #[allow(clippy::cast_precision_loss)]
    let mut units = num_bytes as f64 / (1_u64 << (10 * unit)) as f64;
    #[allow(clippy::float_cmp)]
    if units.round_ties_even() == 1024.0 {
        unit += 1;
        units /= 1024.0;
    }
    if unit >= UNITS.len() {
        let shift = 10 * (unit - (UNITS.len() - 1));
        units *= f64::from(1_u32 << shift);
        unit = UNITS.len() - 1;
    }
    let name = UNITS[unit];
    if unit == 0 {
        format!("{units:.0} {name}")
    } else if units.round_ties_even() < 1000.0 {
        // `f"{n_units:#.3g}"`: three significant digits, the point kept.
        let scientific = format!("{units:.2e}");
        let (mantissa, exponent) = scientific.split_once('e').expect("Rust writes an exponent");
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        let point = usize::try_from(exponent.parse::<i32>().expect("an exponent") + 1)
            .expect("at least one unit")
            .min(digits.len());
        format!("{}.{} {name}", &digits[..point], &digits[point..])
    } else {
        format!("{units:.0}. {name}")
    }
}

/// The dimensions of a numpy array at most (`NPY_MAXDIMS` of numpy 2.4.6).
pub const MAX_DIMENSIONS: usize = 64;

/// Why an array of a shape is not created.
///
/// The first four are the refusals of numpy (`np.zeros`, `np.ones`, `np.full`, measured
/// on numpy 2.4.6) and, without the first, of numba compiled code (`np.zeros`, `np.empty`,
/// numba 0.68.1), and `Display` writes the message of their `ValueError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateError {
    /// More than [`MAX_DIMENSIONS`] dimensions. numpy refuses that before it looks at a
    /// length: a negative or a too long one behind it does not show.
    Rank {
        /// The number of dimensions.
        found: usize,
    },
    /// A dimension that does not fit a signed 64 bit int.
    Dimension,
    /// A negative dimension.
    Negative,
    /// More bytes than a signed 64 bit int counts.
    TooBig,
    /// More bytes than [`MEMORY_BOUND`], or than this machine gives: not an exception of
    /// the reference, whose outcome depends on the memory of its machine.
    Memory {
        /// The shape as Python writes it.
        shape: String,
        /// The bytes of the elements.
        bytes: u64,
    },
}

impl fmt::Display for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rank { found } => write!(
                f,
                "maximum supported dimension for an ndarray is currently {MAX_DIMENSIONS}, \
                 found {found}"
            ),
            Self::Dimension => f.write_str("Maximum allowed dimension exceeded"),
            Self::Negative => f.write_str("negative dimensions are not allowed"),
            Self::TooBig => f.write_str(
                "array is too big; `arr.size * arr.dtype.itemsize` is larger than the maximum \
                 possible size.",
            ),
            Self::Memory { shape, bytes } => write!(
                f,
                "an array of shape {shape} takes {bytes} bytes: whether the reference gets \
                 them depends on the memory of its machine, and the port creates no array \
                 above {MEMORY_BOUND} bytes"
            ),
        }
    }
}

impl std::error::Error for CreateError {}

impl crate::PyException for CreateError {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

/// Who creates an array: their checks of a shape differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Creator {
    /// `np.zeros(shape)` and its relatives in Python code.
    Numpy,
    /// `np.zeros(shape)` and `np.empty(shape)` in numba compiled code.
    Numba,
}

/// Returns the bytes of one element as numpy counts them (at least 1).
fn item_size<T>() -> i64 {
    i64::try_from(std::mem::size_of::<T>().max(1)).expect("the size of a type fits 64 bits")
}

/// Returns the number of elements of an array of these dimensions, if its creator makes
/// one.
///
/// numpy (`PyArray_NewFromDescr`, measured): more than [`MAX_DIMENSIONS`] dimensions are
/// refused first, then a dimension outside the signed 64 bit ints, wherever it stands.
/// Then the dimensions in their order: a negative one is
/// refused; one that is not 0 multiplies the bytes, which must stay within `i64::MAX`. A
/// dimension of 0 is skipped there, so `(0, 2**60)` of 8 byte elements is too big and
/// `(0, 2**60 - 1)` is an empty array.
///
/// numba (`numba/np/arrayobj.py:_empty_nd_impl`, measured): the product of all dimensions
/// in their order, then times the element size, each step within `i64::MAX`. A dimension
/// of 0 does not end the check: `(2**60 - 1, 9, 0)` is too big, `(0, 9, 2**62)` is empty.
/// (The number of dimensions is not checked there: a shape in compiled code is a tuple
/// the code of the reference writes, of up to three lengths.)
fn elements_of<T>(dimensions: &[i128], creator: Creator) -> Result<usize, CreateError> {
    if creator == Creator::Numpy && dimensions.len() > MAX_DIMENSIONS {
        return Err(CreateError::Rank {
            found: dimensions.len(),
        });
    }
    if dimensions
        .iter()
        .any(|&dimension| i64::try_from(dimension).is_err())
    {
        return Err(CreateError::Dimension);
    }
    let mut bytes = item_size::<T>();
    let mut elements = 1_i64;
    let mut empty = false;
    for &dimension in dimensions {
        let dimension = i64::try_from(dimension).expect("checked above");
        if dimension < 0 {
            return Err(CreateError::Negative);
        }
        match creator {
            Creator::Numpy => {
                if dimension == 0 {
                    empty = true;
                } else {
                    bytes = bytes.checked_mul(dimension).ok_or(CreateError::TooBig)?;
                }
            }
            Creator::Numba => {
                elements = elements.checked_mul(dimension).ok_or(CreateError::TooBig)?;
            }
        }
    }
    let elements = match creator {
        Creator::Numpy if empty => 0,
        Creator::Numpy => bytes / item_size::<T>(),
        Creator::Numba => {
            elements
                .checked_mul(item_size::<T>())
                .ok_or(CreateError::TooBig)?;
            elements
        }
    };
    Ok(usize::try_from(elements).expect("not negative"))
}

/// Returns the dimensions as numpy takes them.
fn signed(shape: &[usize]) -> Vec<i128> {
    shape.iter().map(|&length| length as i128).collect()
}

/// A shape and a number of elements that do not belong together, or a shape no numpy
/// array has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeError {
    shape: Vec<usize>,
    elements: usize,
    refused: Option<CreateError>,
}

impl fmt::Display for ShapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.refused {
            Some(refused) => write!(f, "numpy has no array of shape {:?}: {refused}", self.shape),
            None => write!(
                f,
                "an array of shape {:?} cannot hold {} elements",
                self.shape, self.elements
            ),
        }
    }
}

impl std::error::Error for ShapeError {}

/// A dense array in row-major (C) order, the layout of the numpy arrays of the reference.
///
/// Elements are read and written with an index array, `a[[row, column]]`. Like in the
/// compiled Python code an index is one position per dimension; unlike there, a wrong
/// number of positions or a position outside the array panics, and negative positions do
/// not exist.
///
/// An array of [`NdArray::from_vec`], [`NdArray::filled`] and [`NdArray::try_filled`] has
/// a shape a numpy array of the same element size can have: at most 64 dimensions, none
/// above `i64::MAX`, and not more than `i64::MAX` bytes over the dimensions that are not 0
/// (see [`CreateError`]). So `(0, 2**63)` is no such array, and what the reference is
/// called with from Python is always one of them.
///
/// Compiled code makes more: numba checks the product of the dimensions in their order,
/// so `(1, 1, 1, 0, 2**60)` is an array of [`NdArray::try_filled_compiled`] that numpy
/// refuses, and a part of it, `(0, 2**60)`, is one of [`NdArray::from_vec_compiled`]. Such
/// an array has no elements. Code that takes any array must not assume numpy's limits.
#[derive(Debug, Clone, PartialEq)]
pub struct NdArray<T> {
    shape: Vec<usize>,
    data: Vec<T>,
}

impl<T> NdArray<T> {
    /// Returns the array of the given shape over `data` in C order.
    ///
    /// # Errors
    ///
    /// If the shape does not have `data.len()` elements, or is one numpy refuses: the
    /// reference cannot hold such an array, so no input has it.
    pub fn from_vec(shape: &[usize], data: Vec<T>) -> Result<Self, ShapeError> {
        let refuse = |refused| ShapeError {
            shape: shape.to_vec(),
            elements: data.len(),
            refused,
        };
        let elements = elements_of::<T>(&signed(shape), Creator::Numpy)
            .map_err(|error| refuse(Some(error)))?;
        if elements != data.len() {
            return Err(refuse(None));
        }
        Ok(Self {
            shape: shape.to_vec(),
            data,
        })
    }

    /// Returns the array of the given shape over `data` in C order, for an array that
    /// compiled code holds: an array numba made ([`NdArray::try_filled_compiled`]), a part
    /// `a[i, j]` of one, or the result of arithmetic on such parts. No rule of a creator is
    /// applied: a part has the lengths of its array, whatever their product.
    ///
    /// # Errors
    ///
    /// If the shape does not have `data.len()` elements: none with a dimension of 0, else
    /// the product of the dimensions.
    pub fn from_vec_compiled(shape: &[usize], data: Vec<T>) -> Result<Self, ShapeError> {
        let elements = if shape.contains(&0) {
            Some(0)
        } else {
            shape
                .iter()
                .try_fold(1_usize, |product, &length| product.checked_mul(length))
        };
        if elements != Some(data.len()) {
            return Err(ShapeError {
                shape: shape.to_vec(),
                elements: data.len(),
                refused: None,
            });
        }
        Ok(Self {
            shape: shape.to_vec(),
            data,
        })
    }

    /// Returns the length of each dimension.
    #[must_use]
    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    /// Returns the number of elements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Returns whether the array has no elements.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Returns the elements in C order.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.data
    }

    /// Returns the elements in C order for writing.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.data
    }

    /// Returns the elements in C order and drops the shape.
    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.data
    }

    /// Returns the shape and the elements in C order for writing.
    pub(crate) fn parts_mut(&mut self) -> (&[usize], &mut [T]) {
        (&self.shape, &mut self.data)
    }

    /// Returns the position of an element in the data.
    fn offset<const N: usize>(&self, index: [usize; N]) -> usize {
        assert!(
            N == self.shape.len(),
            "index {index:?} has {N} positions, the array has shape {:?}",
            self.shape
        );
        let mut offset = 0;
        for (&position, &length) in index.iter().zip(&self.shape) {
            assert!(
                position < length,
                "index {index:?} is outside shape {:?}",
                self.shape
            );
            offset = offset * length + position;
        }
        offset
    }
}

impl<T: Clone> NdArray<T> {
    /// Returns an array of the given shape with every element set to `value`.
    ///
    /// `NdArray::filled(&[n, m], 0.0)` is `np.zeros((n, m))` for a shape the code itself
    /// fixes. Where a length comes from an argument, use [`NdArray::try_filled`].
    ///
    /// # Panics
    ///
    /// If numpy refuses the shape (see [`CreateError`]).
    #[must_use]
    pub fn filled(shape: &[usize], value: T) -> Self {
        let elements = elements_of::<T>(&signed(shape), Creator::Numpy)
            .unwrap_or_else(|error| panic!("shape {shape:?}: {error}"));
        Self {
            shape: shape.to_vec(),
            data: vec![value; elements],
        }
    }

    /// Returns an array of the given shape with every element set to `value`, as numpy
    /// creates it in Python code: `np.zeros(shape)`, `np.ones(shape)`, `np.full(shape, v)`.
    ///
    /// # Errors
    ///
    /// [`CreateError`]: what numpy refuses, and more memory than [`MEMORY_BOUND`] or than
    /// this machine gives.
    pub fn try_filled(shape: &[usize], value: T) -> Result<Self, CreateError> {
        Self::try_filled_signed(&signed(shape), value)
    }

    /// Returns [`NdArray::try_filled`] for dimensions that are Python ints: they can be
    /// negative or beyond 64 bits, which numpy refuses.
    ///
    /// # Errors
    ///
    /// See [`NdArray::try_filled`].
    pub fn try_filled_signed(dimensions: &[i128], value: T) -> Result<Self, CreateError> {
        let elements = elements_of::<T>(dimensions, Creator::Numpy)?;
        let shape: Vec<usize> = dimensions
            .iter()
            .map(|&dimension| usize::try_from(dimension).expect("checked not to be negative"))
            .collect();
        Self::allocate(shape, elements, value)
    }

    /// Returns an array of the given shape with every element set to `value`, as numba
    /// compiled code creates it: `np.zeros(shape)` and `np.empty(shape)`, whose elements
    /// the code writes before it reads them.
    ///
    /// # Errors
    ///
    /// [`CreateError`]: what numba refuses (its check differs from numpy's for a shape
    /// with a dimension of 0), and more memory than [`MEMORY_BOUND`] or than this machine
    /// gives.
    pub fn try_filled_compiled(shape: &[usize], value: T) -> Result<Self, CreateError> {
        let elements = elements_of::<T>(&signed(shape), Creator::Numba)?;
        Self::allocate(shape.to_vec(), elements, value)
    }

    /// Allocates the elements of a shape its creator accepted.
    fn allocate(shape: Vec<usize>, elements: usize, value: T) -> Result<Self, CreateError> {
        let bytes = elements as u64 * item_size::<T>().unsigned_abs();
        let memory = || CreateError::Memory {
            shape: shape_repr(&shape),
            bytes,
        };
        if bytes > MEMORY_BOUND {
            return Err(memory());
        }
        let mut data = Vec::new();
        data.try_reserve_exact(elements).map_err(|_| memory())?;
        data.resize(elements, value);
        Ok(Self { shape, data })
    }
}

impl<T, const N: usize> Index<[usize; N]> for NdArray<T> {
    type Output = T;

    fn index(&self, index: [usize; N]) -> &T {
        &self.data[self.offset(index)]
    }
}

impl<T, const N: usize> IndexMut<[usize; N]> for NdArray<T> {
    fn index_mut(&mut self, index: [usize; N]) -> &mut T {
        let offset = self.offset(index);
        &mut self.data[offset]
    }
}

#[cfg(test)]
mod tests {
    /// The sizes as numpy 2.4.6 shows them (`_ArrayMemoryError._size_to_string`).
    #[test]
    fn sizes_as_numpy_shows_them() {
        for (bytes, shown) in [
            (0, "0 bytes"),
            (1, "1 bytes"),
            (1023, "1023 bytes"),
            (1024, "1.00 KiB"),
            (1536, "1.50 KiB"),
            // Ties of three digits round to even, in `#.3g` and in `#.0f`.
            (1152, "1.12 KiB"),
            (1408, "1.38 KiB"),
            (102_912, "100. KiB"),
            (1_024_512, "1000. KiB"),
            (1_025_536, "1002. KiB"),
            (10_240, "10.0 KiB"),
            (262_144, "256. KiB"),
            (1_048_064, "1.00 MiB"),
            (1_022_976, "999. KiB"),
            (1_023_488, "1000. KiB"),
            (1_023_999, "1000. KiB"),
            (2_178_048, "2.08 MiB"),
            (9_223_372_036_854_775_800, "8.00 EiB"),
            (72_057_594_037_927_985 * 8, "512. PiB"),
        ] {
            assert_eq!(super::size_to_string(bytes), shown, "{bytes}");
        }
    }

    use super::*;

    #[test]
    fn elements_are_in_c_order() {
        let array = NdArray::from_vec(&[2, 3], vec![0, 1, 2, 10, 11, 12]).unwrap();
        assert_eq!(array[[0, 2]], 2);
        assert_eq!(array[[1, 0]], 10);
        assert_eq!(array.shape(), &[2, 3]);
        assert_eq!(array.len(), 6);
    }

    #[test]
    fn writes_reach_the_element() {
        let mut array = NdArray::filled(&[2, 2, 2], 0.0);
        array[[1, 0, 1]] = 5.0;
        assert_eq!(array.as_slice(), &[0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0]);
    }

    #[test]
    fn a_shape_must_fit_the_data() {
        let error = NdArray::from_vec(&[2, 2], vec![1, 2, 3]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "an array of shape [2, 2] cannot hold 3 elements"
        );
    }

    #[test]
    fn an_array_without_dimensions_has_one_element() {
        let array = NdArray::from_vec(&[], vec![7]).unwrap();
        assert_eq!(array[[]], 7);
    }

    #[test]
    fn a_shape_numpy_refuses_is_no_array() {
        // No test allocates by these sizes: the buffers are empty.
        let dimension = NdArray::<f64>::from_vec(&[0, 1 << 63], Vec::new()).unwrap_err();
        assert_eq!(
            dimension.to_string(),
            "numpy has no array of shape [0, 9223372036854775808]: Maximum allowed dimension \
             exceeded"
        );
        let bytes = NdArray::<f64>::from_vec(&[0, 1 << 60], Vec::new()).unwrap_err();
        assert!(bytes.to_string().ends_with("the maximum possible size."));
        assert!(NdArray::<f64>::from_vec(&[0, (1 << 60) - 1], Vec::new()).is_ok());
        assert!(NdArray::<bool>::from_vec(&[0, (1 << 63) - 1], Vec::new()).is_ok());
    }

    // The outcomes are those of numpy 2.4.6 and numba 0.68.1 for the same shapes
    // (`np.zeros(shape)` in Python and in a compiled function).
    #[test]
    fn numpy_checks_the_dimensions_in_its_order() {
        let create = |dimensions: &[i128]| {
            NdArray::try_filled_signed(dimensions, 0.0).map(|array| array.shape().to_vec())
        };
        assert_eq!(create(&[-1, 1 << 63]), Err(CreateError::Dimension));
        assert_eq!(create(&[0, -(1 << 63) - 1]), Err(CreateError::Dimension));
        assert_eq!(create(&[-1, 1 << 62]), Err(CreateError::Negative));
        assert_eq!(create(&[1 << 62, -1]), Err(CreateError::TooBig));
        assert_eq!(create(&[0, 1 << 60]), Err(CreateError::TooBig));
        assert_eq!(create(&[0, (1 << 60) - 1]), Ok(vec![0, (1 << 60) - 1]));
        assert_eq!(create(&[2, 3]), Ok(vec![2, 3]));
        assert_eq!(
            NdArray::try_filled(&[1 << 40], 0.0),
            Err(CreateError::Memory {
                shape: "(1099511627776,)".to_owned(),
                bytes: 1 << 43
            })
        );
    }

    #[test]
    fn numba_multiplies_all_dimensions() {
        let create =
            |shape: &[usize]| NdArray::try_filled_compiled(shape, 0.0).map(|array| array.len());
        assert_eq!(create(&[(1 << 60) - 1, 9, 0]), Err(CreateError::TooBig));
        assert_eq!(create(&[1 << 58, 9, 0]), Ok(0));
        assert_eq!(create(&[0, 9, 1 << 62]), Ok(0));
        assert_eq!(create(&[2, 1 << 62, 0]), Err(CreateError::TooBig));
        assert_eq!(create(&[1 << 60]), Err(CreateError::TooBig));
        assert!(matches!(
            create(&[(1 << 60) - 1]),
            Err(CreateError::Memory { .. })
        ));
        assert_eq!(create(&[2, 3]), Ok(6));
    }

    #[test]
    #[should_panic(expected = "outside shape")]
    fn a_position_outside_panics() {
        let array = NdArray::filled(&[2, 3], 0);
        let _ = array[[0, 3]];
    }

    #[test]
    #[should_panic(expected = "has 1 positions")]
    fn a_wrong_number_of_positions_panics() {
        let array = NdArray::filled(&[2, 3], 0);
        let _ = array[[1]];
    }
}
