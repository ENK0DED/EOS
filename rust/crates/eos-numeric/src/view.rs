//! A two-dimensional window into the elements of an array.

use std::ops::Index;

use crate::NdArray;

/// A two-dimensional array that borrows its elements: a whole [`NdArray`] of two
/// dimensions or `a[i]` of one of three dimensions.
///
/// In numpy `a[i]` is a view, and the compiled functions of the reference take either
/// kind for the same parameter (the plan of one simulation, or one plan of a batch).
/// Elements are read with `view[[row, column]]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View2<'a, T> {
    data: &'a [T],
    rows: usize,
    columns: usize,
}

impl<'a, T> View2<'a, T> {
    /// Returns the view of `rows` times `columns` elements in C order.
    ///
    /// # Panics
    ///
    /// If `data` does not hold `rows * columns` elements.
    #[must_use]
    pub fn new(data: &'a [T], rows: usize, columns: usize) -> Self {
        assert!(
            rows.checked_mul(columns) == Some(data.len()),
            "a view of shape [{rows}, {columns}] cannot hold {} elements",
            data.len()
        );
        Self {
            data,
            rows,
            columns,
        }
    }

    /// Returns the view of a whole array of two dimensions.
    ///
    /// # Panics
    ///
    /// If the array does not have two dimensions.
    #[must_use]
    pub fn of(array: &'a NdArray<T>) -> Self {
        match *array.shape() {
            [rows, columns] => Self::new(array.as_slice(), rows, columns),
            ref shape => panic!("expected two dimensions, found shape {shape:?}"),
        }
    }

    /// Returns `array[index]` of an array of three dimensions.
    ///
    /// # Panics
    ///
    /// If the array does not have three dimensions or `index` is outside the first one.
    #[must_use]
    pub fn plane(array: &'a NdArray<T>, index: usize) -> Self {
        match *array.shape() {
            [planes, rows, columns] => {
                assert!(
                    index < planes,
                    "index {index} is outside shape {:?}",
                    array.shape()
                );
                let size = rows * columns;
                Self::new(
                    &array.as_slice()[index * size..(index + 1) * size],
                    rows,
                    columns,
                )
            }
            ref shape => panic!("expected three dimensions, found shape {shape:?}"),
        }
    }

    /// Returns the number of rows.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Returns the number of columns.
    #[must_use]
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// Returns the elements of a row.
    ///
    /// # Panics
    ///
    /// If `row` is outside the view.
    #[must_use]
    pub fn row(&self, row: usize) -> &'a [T] {
        assert!(row < self.rows, "row {row} is outside {} rows", self.rows);
        &self.data[row * self.columns..(row + 1) * self.columns]
    }
}

impl<T> Index<[usize; 2]> for View2<'_, T> {
    type Output = T;

    fn index(&self, [row, column]: [usize; 2]) -> &T {
        assert!(
            row < self.rows && column < self.columns,
            "index [{row}, {column}] is outside shape [{}, {}]",
            self.rows,
            self.columns
        );
        &self.data[row * self.columns + column]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plane_is_a_slab_of_the_array() {
        let array = NdArray::from_vec(&[2, 2, 3], (0..12).collect()).unwrap();
        let plane = View2::plane(&array, 1);
        assert_eq!((plane.rows(), plane.columns()), (2, 3));
        assert_eq!(plane[[0, 0]], 6);
        assert_eq!(plane[[1, 2]], 11);
        assert_eq!(plane.row(1), &[9, 10, 11]);
    }

    #[test]
    fn a_whole_array_is_its_own_view() {
        let array = NdArray::from_vec(&[2, 2], vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        let view = View2::of(&array);
        assert_eq!(view[[1, 0]], 3.0);
        assert_eq!(view.row(0), &[1.0, 2.0]);
    }

    #[test]
    fn a_view_without_columns_has_empty_rows() {
        let array = NdArray::<i64>::filled(&[3, 0], 0);
        let view = View2::of(&array);
        assert_eq!(view.rows(), 3);
        assert!(view.row(2).is_empty());
    }

    #[test]
    #[should_panic(expected = "is outside shape")]
    fn a_position_outside_panics() {
        let array = NdArray::filled(&[2, 3], 0);
        let _ = View2::of(&array)[[0, 3]];
    }
}
