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
//!    wrapping. So for 8 byte elements only the low 61 bits of the offset count. The views
//!    here take the element types of the reference ([`Element`]: 8 byte floats and ints, 1
//!    byte bools and uint8), whose sizes are powers of two; for another size the offsets that reach
//!    an element are not a mask of the low bits, and the views do not compile.
//! 4. `a[i]` of an array of more dimensions is the same array from another start: a later
//!    access adds its offset to that start, and nothing checks either.
//! 5. An index the code computes as `n - 1` from a signed int is counted from the end if
//!    `n` is below 1, also where the difference does not fit 64 bits ([`Predecessor`]).
//! 6. An array with more dimensions than the code has positions for: `a[i, j] = value`
//!    writes the value to every element of the part `a[i, j]`, and `a[i, j]` in a
//!    comparison is that part ([`Leading`], [`LeadingMut`]). numba compiles both. Where
//!    the reference does something else with `a[i, j]`, a number is needed and numba
//!    refuses the call; those arrays are taken with [`Unchecked::of`].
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
        /// Whether the code of the reference also fits an array of more dimensions.
        more: bool,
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
                more,
            } => write!(
                f,
                "{array} has {found} dimensions, the compiled reference is written for \
                 {expected}{}",
                if *more { " or more" } else { "" }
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

/// The index `n - 1` that compiled code computes from a signed int `n`.
///
/// numba subtracts without a wrap (`sub nsw`), so LLVM decides "the index is negative" by
/// `n < 1` and not by the sign of the difference. For every `n` above `i64::MIN` both are
/// the same, and the index is `n - 1` as an `i64`. For `i64::MIN` the index is counted
/// from the end although the wrapped difference is `i64::MAX`: its offset is
/// `i64::MAX + length`, wrapping. Measured on numba 0.68.1 with `a[1, i - 1]` and with
/// `thermal.py:base_electric_w` for rows of 1 to 9 columns: with 8 byte elements that is
/// the last column of the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Predecessor(pub i64);

impl fmt::Display for Predecessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", i128::from(self.0) - 1)
    }
}

impl Position for Predecessor {
    fn offset(self, length: usize) -> i64 {
        let index = self.0.wrapping_sub(1);
        if self.0 < 1 {
            index.wrapping_add(bits(length))
        } else {
            index
        }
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

mod sealed {
    /// Keeps [`super::Element`] to the types of this module.
    pub trait Sealed {}
    impl Sealed for f64 {}
    impl Sealed for i64 {}
    impl Sealed for bool {}
    impl Sealed for u8 {}
}

/// An element type of the arrays of the reference: `float64`, `int64`, `bool` and
/// `uint8`.
///
/// The trait is sealed. The address rule of the views (step 3 of the module description)
/// holds for elements of 2^k bytes: the address wraps at 2^64 bytes, so the element number
/// wraps at 2^(64 - k). For another size (a packed record of 3 bytes, say) the offset
/// `2^62` is `3 * 2^62` bytes away and reaches no element, which a mask of low bits does
/// not express.
pub trait Element: Copy + sealed::Sealed {
    /// The `k` of the element size 2^k bytes.
    const SIZE_BITS: u32;
}

impl Element for f64 {
    const SIZE_BITS: u32 = 3;
}

impl Element for i64 {
    const SIZE_BITS: u32 = 3;
}

impl Element for bool {
    const SIZE_BITS: u32 = 0;
}

impl Element for u8 {
    const SIZE_BITS: u32 = 0;
}

// The sizes the constants above state.
const _: () = assert!(
    std::mem::size_of::<f64>() == 8
        && std::mem::size_of::<i64>() == 8
        && std::mem::size_of::<bool>() == 1
        && std::mem::size_of::<u8>() == 1
);

/// Returns the element an offset from a start reaches, `None` outside the `elements` of
/// the array (step 3 of the module description).
fn element<T: Element>(elements: usize, start: u64, offset: i64) -> Option<usize> {
    // The address wraps at 2^64 bytes, the element number at 2^64 / size.
    let reached = start.wrapping_add(offset.cast_unsigned()) & (u64::MAX >> T::SIZE_BITS);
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
        more: false,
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

impl<'a, T: Element, const N: usize> Unchecked<'a, T, N> {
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

impl<'a, T: Element> Unchecked<'a, T, 1> {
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

impl<'a, T: Element, const N: usize> UncheckedMut<'a, T, N> {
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

impl<'a, T: Element> UncheckedMut<'a, T, 1> {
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
        impl<'a, T: Element> Unchecked<'a, T, $n> {
            /// Returns `a[position]`: the same memory from another start, which can be
            /// outside (only an access through the result finds that).
            #[must_use]
            pub fn sub(&self, position: impl Position) -> Unchecked<'a, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position, &[]);
                Unchecked::at(self.array, self.memory, start, shape)
            }
        }

        impl<T: Element> UncheckedMut<'_, T, $n> {
            /// Returns `a[position]` for reading and writing: the same memory from another
            /// start, which can be outside (only an access through the result finds that).
            #[must_use]
            pub fn sub_mut(&mut self, position: impl Position) -> UncheckedMut<'_, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position, &[]);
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

/// Returns the start and the shape of `a[position]`. `rest` holds the lengths of the
/// dimensions behind those of `shape`.
fn sub_start<const N: usize, const M: usize>(
    start: u64,
    shape: &[usize; N],
    position: impl Position,
    rest: &[usize],
) -> (u64, [usize; M]) {
    let mut later = [0; M];
    later.copy_from_slice(&shape[1..]);
    let offset = position
        .offset(shape[0])
        .wrapping_mul(stride(&later))
        .wrapping_mul(stride(rest));
    (start.wrapping_add(offset.cast_unsigned()), later)
}

sub_view!(2, 1);
sub_view!(3, 2);

/// Returns the leading `N` lengths of a shape and the lengths behind them.
fn leading_shape<'s, const N: usize>(
    array: &'static str,
    shape: &'s [usize],
) -> Result<([usize; N], &'s [usize]), Error> {
    match shape.split_at_checked(N) {
        Some((leading, rest)) => Ok((<[usize; N]>::try_from(leading).expect("split at N"), rest)),
        None => Err(Error::Dimensions {
            array,
            expected: N,
            found: shape.len(),
            more: true,
        }),
    }
}

/// Returns where the part `a[index]` lies in the memory: its first element and their
/// number. `None` if one of its elements is outside. A part without elements is nowhere,
/// and inside.
fn part<T: Element>(
    elements: usize,
    start: u64,
    offset: i64,
    rest: &[usize],
) -> Option<std::ops::Range<usize>> {
    let length = stride(rest);
    if rest.contains(&0) {
        return Some(0..0);
    }
    let first = element::<T>(elements, start, offset.wrapping_mul(length))?;
    let end = first.checked_add(usize::try_from(length).ok()?)?;
    (end <= elements).then_some(first..end)
}

/// Builds the error of an access outside the memory of an array with further axes.
#[cold]
fn outside_part<const N: usize>(
    array: &'static str,
    index: impl Indices<N>,
    shape: &[usize; N],
    rest: &[usize],
    write: bool,
) -> Error {
    let whole: Vec<usize> = shape.iter().chain(rest).copied().collect();
    Error::Outside {
        array,
        index: index.text(),
        shape: shape_repr(&whole),
        write,
    }
}

/// An array of `N` or more dimensions as compiled code reads it with `N` positions: point
/// 6 of the module description. With exactly `N` dimensions a part is one element.
#[derive(Debug, Clone, Copy)]
pub struct Leading<'a, T, const N: usize> {
    array: &'static str,
    memory: &'a [T],
    start: u64,
    shape: [usize; N],
    rest: &'a [usize],
}

impl<'a, T: Element, const N: usize> Leading<'a, T, N> {
    /// Returns the view of a whole array. `array` is its name in messages.
    ///
    /// # Errors
    ///
    /// [`Error::Dimensions`] if the array has fewer than `N` dimensions.
    pub fn of(array: &'static str, source: &'a NdArray<T>) -> Result<Self, Error> {
        let (shape, rest) = leading_shape(array, source.shape())?;
        Ok(Self {
            array,
            memory: source.as_slice(),
            start: 0,
            shape,
            rest,
        })
    }

    /// Returns the lengths of the `N` dimensions the code has positions for.
    #[must_use]
    pub fn shape(&self) -> [usize; N] {
        self.shape
    }

    /// Returns the lengths of the dimensions behind them: the shape of a part.
    #[must_use]
    pub fn rest(&self) -> &'a [usize] {
        self.rest
    }

    /// Returns the elements of the part `a[index]` in C order: one element for an array of
    /// `N` dimensions.
    ///
    /// # Errors
    ///
    /// [`Error::Outside`] if an element of the part is outside the memory of the array.
    pub fn part(&self, index: impl Indices<N>) -> Result<&'a [T], Error> {
        match part::<T>(
            self.memory.len(),
            self.start,
            index.offset(&self.shape),
            self.rest,
        ) {
            Some(range) => Ok(&self.memory[range]),
            None => Err(outside_part(
                self.array,
                index,
                &self.shape,
                self.rest,
                false,
            )),
        }
    }
}

impl<'a, T: Element> From<Unchecked<'a, T, 2>> for Leading<'a, T, 2> {
    fn from(view: Unchecked<'a, T, 2>) -> Self {
        Self {
            array: view.array,
            memory: view.memory,
            start: view.start,
            shape: view.shape,
            rest: &[],
        }
    }
}

/// An array of `N` or more dimensions as compiled code writes it with `N` positions:
/// point 6 of the module description. With exactly `N` dimensions a part is one element.
#[derive(Debug)]
pub struct LeadingMut<'a, T, const N: usize> {
    array: &'static str,
    memory: &'a mut [T],
    start: u64,
    shape: [usize; N],
    rest: &'a [usize],
}

impl<'a, T: Element, const N: usize> LeadingMut<'a, T, N> {
    /// Returns the view of a whole array. `array` is its name in messages.
    ///
    /// # Errors
    ///
    /// [`Error::Dimensions`] if the array has fewer than `N` dimensions.
    pub fn of(array: &'static str, source: &'a mut NdArray<T>) -> Result<Self, Error> {
        let (whole, memory) = source.parts_mut();
        let (shape, rest) = leading_shape(array, whole)?;
        Ok(Self {
            array,
            memory,
            start: 0,
            shape,
            rest,
        })
    }

    /// Returns the lengths of the `N` dimensions the code has positions for.
    #[must_use]
    pub fn shape(&self) -> [usize; N] {
        self.shape
    }

    /// Writes `value` to every element of the part `a[index]`: `a[index] = value`. For an
    /// array of `N` dimensions that is one element, and a part without elements takes
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Outside`] if an element of the part is outside the memory of the array.
    /// Nothing was written then.
    pub fn fill(&mut self, index: impl Indices<N>, value: T) -> Result<(), Error> {
        match part::<T>(
            self.memory.len(),
            self.start,
            index.offset(&self.shape),
            self.rest,
        ) {
            Some(range) => {
                self.memory[range].fill(value);
                Ok(())
            }
            None => Err(outside_part(
                self.array,
                index,
                &self.shape,
                self.rest,
                true,
            )),
        }
    }
}

impl<'a, T: Element> LeadingMut<'a, T, 1> {
    /// Returns the view of a one-dimensional array.
    #[must_use]
    pub fn slice(array: &'static str, memory: &'a mut [T]) -> Self {
        let shape = [memory.len()];
        Self {
            array,
            memory,
            start: 0,
            shape,
            rest: &[],
        }
    }
}

/// Implements `a[i]` for an array with `$n` leading dimensions: a view with `$m = $n - 1`.
macro_rules! sub_leading {
    ($n:literal, $m:literal) => {
        impl<'a, T: Element> Leading<'a, T, $n> {
            /// Returns `a[position]`: the same memory from another start, which can be
            /// outside (only an access through the result finds that).
            #[must_use]
            pub fn sub(&self, position: impl Position) -> Leading<'a, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position, self.rest);
                Leading {
                    array: self.array,
                    memory: self.memory,
                    start,
                    shape,
                    rest: self.rest,
                }
            }
        }

        impl<T: Element> LeadingMut<'_, T, $n> {
            /// Returns `a[position]` for writing: the same memory from another start,
            /// which can be outside (only an access through the result finds that).
            #[must_use]
            pub fn sub_mut(&mut self, position: impl Position) -> LeadingMut<'_, T, $m> {
                let (start, shape) = sub_start(self.start, &self.shape, position, self.rest);
                LeadingMut {
                    array: self.array,
                    memory: self.memory,
                    start,
                    shape,
                    rest: self.rest,
                }
            }
        }
    };
}

sub_leading!(2, 1);
sub_leading!(3, 2);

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
    fn an_offset_of_two_to_the_sixty_reaches_no_element() {
        // Eight byte elements: the address wraps at 2^61 elements, not before.
        let one = [7_i64];
        let view = Unchecked::slice("one", &one);
        assert_eq!(view.get(0_usize), Ok(7));
        assert!(view.get(1_usize << 60).is_err());
        assert!(view.get(1_i64 << 60).is_err());
        assert_eq!(view.get(1_usize << 61), Ok(7));
        let mut written = [7_i64];
        let mut view = UncheckedMut::slice("one", &mut written);
        assert!(view.set(1_usize << 60, 1).is_err());
        view.set(1_usize << 61, 2).unwrap();
        assert_eq!(written, [2]);
    }

    // What numba 0.68.1 returned for `a[1, n - 1]` and for `thermal.py:base_electric_w`
    // with a count of -2**63 (golden case models/thermal/base_electric_w).
    #[test]
    fn the_predecessor_of_the_smallest_int_is_counted_from_the_end() {
        for width in 1..10 {
            let array = counted(&[2, width]);
            let view = Unchecked::<f64, 2>::of("a", &array).unwrap();
            #[allow(clippy::cast_precision_loss)]
            let last = (2 * width - 1) as f64;
            assert_eq!(view.get((1_usize, Predecessor(i64::MIN))), Ok(last));
            assert_eq!(view.get((1_usize, Predecessor(0))), Ok(last));
            assert_eq!(
                view.get((1_usize, Predecessor(1))),
                Ok(last - (width - 1) as f64)
            );
        }
        assert_eq!(Predecessor(i64::MIN).to_string(), "-9223372036854775809");
        assert_eq!(Predecessor(5).to_string(), "4");
        let one = counted(&[1, 1]);
        let view = Unchecked::<f64, 2>::of("a", &one).unwrap();
        assert_eq!(view.get((0_usize, Predecessor(i64::MIN))), Ok(0.0));
    }

    // The expected values are those numba 0.68.1 wrote for `a[i, j] = value` into
    // `np.arange(12.0).reshape(2, 3, 2)` and arrays of other shapes.
    #[test]
    fn a_write_to_a_part_fills_it() {
        let mut array = counted(&[2, 3, 2]);
        let mut view = LeadingMut::<f64, 2>::of("a", &mut array).unwrap();
        assert_eq!(view.shape(), [2, 3]);
        view.fill([0_usize, 5], -1.0).unwrap(); // the part a[1, 2]
        view.fill((1_usize, -3_i64), -2.0).unwrap(); // the part a[1, 0]
        let error = view.fill([1_usize, 3], 0.0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the compiled reference writes a[1, 3] of shape (2, 3, 2) without a bounds check, \
             outside the memory of the array: what it overwrites does not follow from the input"
        );
        view.sub_mut(0_usize).fill(1_usize, -3.0).unwrap();
        assert_eq!(
            array.as_slice(),
            &[
                0.0, 1.0, -3.0, -3.0, 4.0, 5.0, -2.0, -2.0, 8.0, 9.0, -1.0, -1.0
            ]
        );
    }

    #[test]
    fn a_part_without_elements_takes_nothing() {
        let mut empty = NdArray::<f64>::filled(&[2, 3, 0], 0.0);
        let mut view = LeadingMut::<f64, 2>::of("a", &mut empty).unwrap();
        view.fill([7_usize, 7], 1.0).unwrap();
        let mut narrow = NdArray::<f64>::filled(&[2, 0, 4], 0.0);
        let mut view = LeadingMut::<f64, 2>::of("a", &mut narrow).unwrap();
        assert!(view.fill([0_usize, 0], 1.0).is_err());
    }

    #[test]
    fn a_part_is_read_as_its_elements() {
        let array = counted(&[2, 3, 2]);
        let view = Leading::<f64, 2>::of("a", &array).unwrap();
        assert_eq!(view.rest(), &[2]);
        assert_eq!(view.part([1_usize, 0]), Ok(&[6.0, 7.0][..]));
        assert_eq!(view.sub(1_usize).part(-1_i64), Ok(&[10.0, 11.0][..]));
        assert!(view.part([2_usize, 0]).is_err());
        let exact = Leading::<f64, 3>::of("a", &array).unwrap();
        assert_eq!(exact.part([1_usize, 2, 1]), Ok(&[11.0][..]));
        let error = Leading::<f64, 3>::of("a", &counted(&[2, 3])).unwrap_err();
        assert_eq!(
            error.to_string(),
            "a has 2 dimensions, the compiled reference is written for 3 or more"
        );
        let plane = Unchecked::<f64, 3>::of("a", &array).unwrap().sub(1_usize);
        assert_eq!(Leading::from(plane).part([2_usize, 1]), Ok(&[11.0][..]));
    }

    #[test]
    fn one_byte_elements_wrap_at_the_whole_address_space() {
        let flags = [true, false, true];
        let view = Unchecked::slice("blocked", &flags);
        assert_eq!(view.get(-1_i64), Ok(true));
        assert!(view.get(1_i64 << 61).is_err());
    }
}
