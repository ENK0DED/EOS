//! Array access of numba compiled code: without a bounds check.
//!
//! The compiled functions of the reference (`@njit`) index their arrays unchecked (numba's
//! default, `boundscheck` off). What such an access reads follows from numba's source
//! (`numba/np/arrayobj.py:fix_integer_index`, `numba/core/cgutils.py:get_item_pointer2`)
//! and was measured on the pinned build:
//!
//! 1. A negative signed index gets the length of its axis added, once. An unsigned index
//!    is taken as it is.
//! 2. The positions are combined to one offset in elements, in C order and in 64 bit
//!    arithmetic that wraps: `((i0 * n1) + i1) * n2 + i2`.
//! 3. The address is the start of the array plus the offset times the element size, again
//!    wrapping. So for 8 byte elements only the low 61 bits of the offset count.
//! 4. `a[i]` of an array of more dimensions is the same array from another start: a later
//!    access adds its offset to that start, and nothing checks either.
//!
//! An access that ends inside the memory of the array therefore has a defined result, also
//! with positions outside their axes: `a[0, 5]` of a shape `(2, 3)` is `a[1, 2]`, and an
//! index of `i64::MIN` (the conversion of NaN to an int on x86-64) is the first element of
//! the next row. [`Unchecked`] and [`UncheckedMut`] give that result. An access that ends
//! outside the memory of the array reads or writes whatever is there: its result does not
//! follow from the input, and the access returns [`Error::Outside`].
//!
//! The memory of an array is that of the numpy array the reference allocates, so a view
//! must be built over the whole array ([`Unchecked::of`], then [`Unchecked::sub`]), not
//! over a part of its elements.

use std::fmt;

use crate::NdArray;
use crate::pyfmt::shape_repr;

/// Why an access has no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The access ends outside the memory of the array.
    Outside {
        /// The name of the array in the reference.
        array: &'static str,
        /// The index as the code wrote it, e.g. `0, 2, -9223372036854775808`.
        index: String,
        /// The shape of the array as Python writes it, e.g. `(1, 4, 101)`.
        shape: String,
        /// Whether the access writes.
        write: bool,
    },
    /// The array does not have the number of dimensions of the array of the reference.
    /// numba compiles a function for the dimensions of its arguments and refuses a call
    /// its code does not fit (`TypingError`).
    Dimensions {
        /// The name of the array in the reference.
        array: &'static str,
        /// The number of dimensions of the array of the reference.
        expected: usize,
        /// The number of dimensions found.
        found: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Outside {
                array,
                index,
                shape,
                write,
            } => {
                let (verb, what) = if *write {
                    ("writes", "what it overwrites")
                } else {
                    ("reads", "the value")
                };
                write!(
                    f,
                    "the compiled reference {verb} {array}[{index}] of shape {shape} without a \
                     bounds check, outside the memory of the array: {what} does not follow from \
                     the input"
                )
            }
            Self::Dimensions {
                array,
                expected,
                found,
            } => write!(
                f,
                "{array} has {found} dimensions, the compiled reference is written for {expected}"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// An index along one axis: a signed or an unsigned int.
pub trait Position: Copy + fmt::Display {
    /// Returns the offset along an axis of `length` elements as compiled code computes it:
    /// a negative index plus the length, any other index unchanged. The result can be
    /// outside the axis.
    fn offset(self, length: usize) -> i64;
}

impl Position for i64 {
    fn offset(self, length: usize) -> i64 {
        if self < 0 {
            self.wrapping_add(bits(length))
        } else {
            self
        }
    }
}

impl Position for usize {
    fn offset(self, _length: usize) -> i64 {
        bits(self)
    }
}

/// Returns the 64 bits of an unsigned int as a signed one (64 bit arithmetic wraps).
#[expect(
    clippy::cast_possible_wrap,
    reason = "the wrapping arithmetic of compiled code"
)]
fn bits(value: usize) -> i64 {
    value as i64
}

/// One [`Position`] per dimension of an array: an array `[i, j]` of one type or a tuple
/// `(i, j)` of several, and a single position for one dimension.
pub trait Indices<const N: usize>: Copy {
    /// Returns the offset in elements from the start of an array of this shape, wrapping.
    fn offset(self, shape: &[usize; N]) -> i64;
    /// Returns the index as text, e.g. `0, 2, -1`.
    fn text(self) -> String;
}

/// Adds the position of one more axis to an offset (step 2 of the module description).
fn step<P: Position>(offset: i64, position: P, length: usize) -> i64 {
    offset
        .wrapping_mul(bits(length))
        .wrapping_add(position.offset(length))
}

impl<P: Position, const N: usize> Indices<N> for [P; N] {
    fn offset(self, shape: &[usize; N]) -> i64 {
        let mut offset = 0;
        for (position, &length) in self.into_iter().zip(shape) {
            offset = step(offset, position, length);
        }
        offset
    }

    fn text(self) -> String {
        let parts: Vec<String> = self.iter().map(ToString::to_string).collect();
        parts.join(", ")
    }
}

impl<P: Position> Indices<1> for P {
    fn offset(self, shape: &[usize; 1]) -> i64 {
        Position::offset(self, shape[0])
    }

    fn text(self) -> String {
        self.to_string()
    }
}

impl<P: Position, Q: Position> Indices<2> for (P, Q) {
    fn offset(self, shape: &[usize; 2]) -> i64 {
        step(step(0, self.0, shape[0]), self.1, shape[1])
    }

    fn text(self) -> String {
        format!("{}, {}", self.0, self.1)
    }
}

impl<P: Position, Q: Position, R: Position> Indices<3> for (P, Q, R) {
    fn offset(self, shape: &[usize; 3]) -> i64 {
        step(
            step(step(0, self.0, shape[0]), self.1, shape[1]),
            self.2,
            shape[2],
        )
    }

    fn text(self) -> String {
        format!("{}, {}, {}", self.0, self.1, self.2)
    }
}

/// Returns the element an offset from a start reaches, `None` outside the `elements` of
/// the array (step 3 of the module description).
fn element<T>(elements: usize, start: u64, offset: i64) -> Option<usize> {
    // The address wraps at 2^64 bytes, the element number at 2^64 / size.
    let size_bits = std::mem::size_of::<T>()
        .next_power_of_two()
        .trailing_zeros();
    let reached = start.wrapping_add(offset.cast_unsigned()) & (u64::MAX >> size_bits);
    usize::try_from(reached)
        .ok()
        .filter(|&reached| reached < elements)
}

/// Returns the shape of an array of `N` dimensions.
fn shape_of<T, const N: usize>(
    array: &'static str,
    source: &NdArray<T>,
) -> Result<[usize; N], Error> {
    <[usize; N]>::try_from(source.shape()).map_err(|_| Error::Dimensions {
        array,
        expected: N,
        found: source.shape().len(),
    })
}

/// Returns the number of elements of `a[i]`: the product of the later lengths, wrapping.
fn stride(shape: &[usize]) -> i64 {
    shape
        .iter()
        .fold(1_i64, |product, &length| product.wrapping_mul(bits(length)))
}

/// An array of `N` dimensions as compiled code reads it, see the module description.
#[derive(Debug, Clone, Copy)]
pub struct Unchecked<'a, T, const N: usize> {
    array: &'static str,
    memory: &'a [T],
    start: u64,
    shape: [usize; N],
}

impl<'a, T: Copy, const N: usize> Unchecked<'a, T, N> {
    /// Returns the view of a whole array. `array` is its name in messages.
    ///
    /// # Errors
    ///
    /// [`Error::Dimensions`] if the array does not have `N` dimensions.
    pub fn of(array: &'static str, source: &'a NdArray<T>) -> Result<Self, Error> {
        Ok(Self {
            array,
            memory: source.as_slice(),
            start: 0,
            shape: shape_of(array, source)?,
        })
    }

    /// Returns the view of `shape` that starts `start` elements into `memory`. The start
    /// may be outside the memory, as compiled code takes `a[i]` of any `i`.
    #[must_use]
    pub fn at(array: &'static str, memory: &'a [T], start: u64, shape: [usize; N]) -> Self {
        Self {
            array,
            memory,
            start,
            shape,
        }
    }

    /// Returns the length of each dimension.
    #[must_use]
    pub fn shape(&self) -> [usize; N] {
        self.shape
    }

    /// Returns the memory, the start in it and the shape.
    pub(crate) fn parts(&self) -> (&'a [T], u64, [usize; N]) {
        (self.memory, self.start, self.shape)
    }

    /// Returns the element at an index.
    ///
    /// # Errors
    ///
    /// [`Error::Outside`] if the access ends outside the memory of the array.
    pub fn get(&self, index: impl Indices<N>) -> Result<T, Error> {
        match element::<T>(self.memory.len(), self.start, index.offset(&self.shape)) {
            Some(reached) => Ok(self.memory[reached]),
            None => Err(outside(self.array, index, &self.shape, false)),
        }
    }
}

impl<'a, T: Copy> Unchecked<'a, T, 1> {
    /// Returns the view of a one-dimensional array.
    #[must_use]
    pub fn slice(array: &'static str, memory: &'a [T]) -> Self {
        Self::at(array, memory, 0, [memory.len()])
    }
}

/// Builds the error of an access outside the memory.
#[cold]
fn outside<const N: usize>(
    array: &'static str,
    index: impl Indices<N>,
    shape: &[usize; N],
    write: bool,
) -> Error {
    Error::Outside {
        array,
        index: index.text(),
        shape: shape_repr(shape),
        write,
    }
}

/// An array of `N` dimensions as compiled code reads and writes it, see the module
/// description.
#[derive(Debug)]
pub struct UncheckedMut<'a, T, const N: usize> {
    array: &'static str,
    memory: &'a mut [T],
    start: u64,
    shape: [usize; N],
}

impl<'a, T: Copy, const N: usize> UncheckedMut<'a, T, N> {
    /// Returns the view of a whole array. `array` is its name in messages.
    ///
    /// # Errors
    ///
    /// [`Error::Dimensions`] if the array does not have `N` dimensions.
    pub fn of(array: &'static str, source: &'a mut NdArray<T>) -> Result<Self, Error> {
        let shape = shape_of(array, source)?;
        Ok(Self {
            array,
            memory: source.as_mut_slice(),
            start: 0,
            shape,
        })
    }

    /// Returns the length of each dimension.
    #[must_use]
    pub fn shape(&self) -> [usize; N] {
        self.shape
    }

    /// Returns the view for reading.
    #[must_use]
    pub fn read(&self) -> Unchecked<'_, T, N> {
        Unchecked::at(self.array, self.memory, self.start, self.shape)
    }

    /// Returns the element at an index.
    ///
    /// # Errors
    ///
    /// [`Error::Outside`] if the access ends outside the memory of the array.
    pub fn get(&self, index: impl Indices<N>) -> Result<T, Error> {
        self.read().get(index)
    }

    /// Writes the element at an index.
    ///
    /// # Errors
    ///
    /// [`Error::Outside`] if the access ends outside the memory of the array. Nothing was
    /// written then.
    pub fn set(&mut self, index: impl Indices<N>, value: T) -> Result<(), Error> {
        match element::<T>(self.memory.len(), self.start, index.offset(&self.shape)) {
            Some(reached) => {
                self.memory[reached] = value;
                Ok(())
            }
            None => Err(outside(self.array, index, &self.shape, true)),
        }
    }
}

impl<'a, T: Copy> UncheckedMut<'a, T, 1> {
    /// Returns the view of a one-dimensional array.
    #[must_use]
    pub fn slice(array: &'static str, memory: &'a mut [T]) -> Self {
        let shape = [memory.len()];
        Self {
            array,
            memory,
            start: 0,
            shape,
        }
    }
}

/// Implements `a[i]` for an array of `$n` dimensions: a view of `$m = $n - 1`.
macro_rules! sub_view {
    ($n:literal, $m:literal) => {
        impl<'a, T: Copy> Unchecked<'a, T, $n> {
            /// Returns `a[position]`: the same memory from another start, which can be
            /// outside (only an access through the result finds that).
            #[must_use]
            pub fn sub(&self, position: impl Position) -> Unchecked<'a, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position);
                Unchecked::at(self.array, self.memory, start, shape)
            }
        }

        impl<T: Copy> UncheckedMut<'_, T, $n> {
            /// Returns `a[position]` for reading and writing: the same memory from another
            /// start, which can be outside (only an access through the result finds that).
            #[must_use]
            pub fn sub_mut(&mut self, position: impl Position) -> UncheckedMut<'_, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position);
                UncheckedMut {
                    array: self.array,
                    memory: self.memory,
                    start,
                    shape,
                }
            }
        }
    };
}

/// Returns the start and the shape of `a[position]`.
fn sub_start<const N: usize, const M: usize>(
    start: u64,
    shape: &[usize; N],
    position: impl Position,
) -> (u64, [usize; M]) {
    let mut rest = [0; M];
    rest.copy_from_slice(&shape[1..]);
    let offset = position.offset(shape[0]).wrapping_mul(stride(&rest));
    (start.wrapping_add(offset.cast_unsigned()), rest)
}

sub_view!(2, 1);
sub_view!(3, 2);

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(shape: &[usize]) -> NdArray<f64> {
        let elements: usize = shape.iter().product();
        #[allow(clippy::cast_precision_loss)]
        let data = (0..elements).map(|value| value as f64).collect();
        NdArray::from_vec(shape, data).unwrap()
    }

    // The expected values are those numba 0.68.1 returned for the same accesses of
    // `np.arange(404.0).reshape(1, 4, 101)` and `np.arange(6.0).reshape(2, 3)`.

    #[test]
    fn a_position_outside_its_axis_reads_the_flat_offset() {
        let array = counted(&[2, 3]);
        let view = Unchecked::<f64, 2>::of("a", &array).unwrap();
        assert_eq!(view.get([0_usize, 5]), Ok(5.0));
        assert_eq!(view.get((1_usize, -6_i64)), Ok(0.0)); // -6 + 3 = -3 from row 1
        assert_eq!(view.get((1_usize, -1_i64)), Ok(5.0));
        assert_eq!(view.sub(0_usize).get(5_usize), Ok(5.0));
        assert_eq!(view.sub(1_usize).get(-6_i64), Ok(0.0));
    }

    #[test]
    fn the_int_of_nan_reads_the_start_of_the_next_row() {
        let array = counted(&[1, 4, 101]);
        let view = Unchecked::<f64, 3>::of("tables", &array).unwrap();
        // i64::MIN + 101, times 8 bytes: only the 101 is left of it.
        assert_eq!(view.get((0_usize, 2_usize, i64::MIN)), Ok(303.0));
        assert_eq!(view.get((0_usize, 0_usize, (1_i64 << 61) + 5)), Ok(5.0));
        assert_eq!(view.get((0_usize, 1_usize, -199_i64)), Ok(3.0));
    }

    #[test]
    fn an_access_outside_the_memory_is_an_error() {
        let array = counted(&[1, 4, 101]);
        let view = Unchecked::<f64, 3>::of("tables", &array).unwrap();
        let error = view.get((0_usize, 3_usize, i64::MIN)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the compiled reference reads tables[0, 3, -9223372036854775808] of shape \
             (1, 4, 101) without a bounds check, outside the memory of the array: the value \
             does not follow from the input"
        );
        assert!(view.get((0_usize, 0_usize, -102_i64)).is_err());
        assert!(view.get([1_usize, 0, 0]).is_err());
        let empty = NdArray::<f64>::filled(&[0, 3], 0.0);
        assert!(
            Unchecked::<f64, 2>::of("a", &empty)
                .unwrap()
                .get([0_usize, 0])
                .is_err()
        );
    }

    #[test]
    fn an_unsigned_index_is_not_counted_from_the_end() {
        let array = counted(&[2, 3]);
        let view = Unchecked::<f64, 2>::of("a", &array).unwrap();
        // 2^63 * 3 elements of 8 bytes wrap to nothing.
        assert_eq!(view.get([1_usize << 63, 1]), Ok(1.0));
        assert!(view.get([usize::MAX, 0]).is_err());
    }

    #[test]
    fn a_write_lands_where_a_read_does() {
        let mut array = counted(&[2, 3]);
        let mut view = UncheckedMut::<f64, 2>::of("a", &mut array).unwrap();
        view.set([0_usize, 4], 40.0).unwrap();
        view.sub_mut(1_usize).set(-3_i64, 30.0).unwrap();
        assert_eq!(view.get([1_usize, 1]), Ok(40.0));
        let error = view.sub_mut(1_usize).set(3_usize, 1.0).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("the compiled reference writes a[3] of shape (3,)")
        );
        assert_eq!(array.as_slice(), &[0.0, 1.0, 2.0, 30.0, 40.0, 5.0]);
    }

    #[test]
    fn another_number_of_dimensions_is_an_error() {
        let array = counted(&[2, 3]);
        let error = Unchecked::<f64, 3>::of("tables", &array).unwrap_err();
        assert_eq!(
            error.to_string(),
            "tables has 2 dimensions, the compiled reference is written for 3"
        );
    }

    #[test]
    fn one_byte_elements_wrap_at_the_whole_address_space() {
        let flags = [true, false, true];
        let view = Unchecked::slice("blocked", &flags);
        assert_eq!(view.get(-1_i64), Ok(true));
        assert!(view.get(1_i64 << 61).is_err());
    }
}
