//! A dense array of any number of dimensions, stored like a numpy array in C order.

use std::fmt;
use std::ops::{Index, IndexMut};

/// A shape and a number of elements that do not belong together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeError {
    shape: Vec<usize>,
    elements: usize,
}

impl fmt::Display for ShapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "an array of shape {:?} cannot hold {} elements",
            self.shape, self.elements
        )
    }
}

impl std::error::Error for ShapeError {}

/// A dense array in row-major (C) order, the layout of the numpy arrays of the reference.
///
/// Elements are read and written with an index array, `a[[row, column]]`. Like in the
/// compiled Python code an index is one position per dimension; unlike there, a wrong
/// number of positions or a position outside the array panics, and negative positions do
/// not exist.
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
    /// If the shape does not have `data.len()` elements.
    pub fn from_vec(shape: &[usize], data: Vec<T>) -> Result<Self, ShapeError> {
        let elements = shape
            .iter()
            .try_fold(1_usize, |product, &n| product.checked_mul(n));
        if elements != Some(data.len()) {
            return Err(ShapeError {
                shape: shape.to_vec(),
                elements: data.len(),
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
    /// `NdArray::filled(&[n, m], 0.0)` is `np.zeros((n, m))`.
    ///
    /// # Panics
    ///
    /// If the number of elements does not fit `usize`.
    #[must_use]
    pub fn filled(shape: &[usize], value: T) -> Self {
        let elements = shape
            .iter()
            .try_fold(1_usize, |product, &n| product.checked_mul(n))
            .unwrap_or_else(|| panic!("shape {shape:?} has too many elements"));
        Self {
            shape: shape.to_vec(),
            data: vec![value; elements],
        }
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
