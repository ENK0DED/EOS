//! A two-dimensional window into the elements of an array.

use std::ops::Index;

use crate::NdArray;
use crate::unchecked::{self, Element, Leading, Position, Unchecked};

/// A two-dimensional array that borrows its elements: a whole [`NdArray`] of two
/// dimensions or `a[i]` of one of three dimensions.
///
/// In numpy `a[i]` is a view, and the compiled functions of the reference take either
/// kind for the same parameter (the plan of one simulation, or one plan of a batch).
/// Elements are read with `view[[row, column]]`, which checks the position. Ported
/// compiled code reads through [`View2::unchecked`] instead: without a check, and for a
/// view of [`View2::plane`] or [`View2::plane_unchecked`] within the memory of the whole
/// array, as numba does.
///
/// Two views are equal if they have the same shape and the same elements
/// (`np.array_equal`), whatever arrays they belong to. A view of
/// [`View2::plane_unchecked`] is the plane its address reaches: `a[2**61]` of 8 byte
/// elements is `a[0]`. A view that lies outside its array, or only partly inside (possible
/// only for one of [`View2::plane_unchecked`]), has no elements to compare and is equal to
/// nothing, itself included.
#[derive(Debug, Clone, Copy)]
pub struct View2<'a, T> {
    /// The elements of the array the view belongs to.
    memory: &'a [T],
    /// The element of `memory` the view starts at; it can be outside.
    start: u64,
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
            memory: data,
            start: 0,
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
                Self {
                    memory: array.as_slice(),
                    start: (index * rows * columns) as u64,
                    rows,
                    columns,
                }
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

    /// Returns where the view lies in its memory, `None` if not all of it is inside.
    fn range(&self) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(self.start).ok()?;
        let end = start.checked_add(self.rows.checked_mul(self.columns)?)?;
        (end <= self.memory.len()).then_some(start..end)
    }

    /// Returns the elements of a row.
    ///
    /// # Panics
    ///
    /// If `row` is outside the view, or the view outside its array (possible only for a
    /// view of [`View2::plane_unchecked`]).
    #[must_use]
    pub fn row(&self, row: usize) -> &'a [T] {
        assert!(row < self.rows, "row {row} is outside {} rows", self.rows);
        let range = self.range().expect("the view is outside its array");
        &self.memory[range][row * self.columns..(row + 1) * self.columns]
    }
}

impl<T: PartialEq> PartialEq for View2<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        match (self.range(), other.range()) {
            (Some(left), Some(right)) => {
                self.rows == other.rows
                    && self.columns == other.columns
                    && self.memory[left] == other.memory[right]
            }
            _ => false,
        }
    }
}

impl<'a, T: Element> View2<'a, T> {
    /// Returns `array[index]` of an array of three dimensions as compiled code takes it:
    /// for any index, also one outside the first dimension. Such a view starts outside its
    /// plane (a negative index counts from the end, once) and has a meaning only for
    /// [`View2::unchecked`].
    ///
    /// # Errors
    ///
    /// If the array does not have three dimensions.
    pub fn plane_unchecked(
        name: &'static str,
        array: &'a NdArray<T>,
        index: impl Position,
    ) -> Result<Self, unchecked::Error> {
        Ok(Unchecked::<T, 3>::of(name, array)?.sub(index).into())
    }

    /// Returns the view as compiled code reads it: any position, without a check, within
    /// the memory of the array the view belongs to. `name` is the name of the array in
    /// messages.
    #[must_use]
    pub fn unchecked(&self, name: &'static str) -> Unchecked<'a, T, 2> {
        Unchecked::at(name, self.memory, self.start, [self.rows, self.columns])
    }

    /// Returns [`View2::unchecked`] as an array whose parts are single elements, for code
    /// that also takes an array of more dimensions there.
    #[must_use]
    pub fn leading(&self, name: &'static str) -> Leading<'a, T, 2> {
        self.unchecked(name).into()
    }
}

impl<'a, T: Element> From<Unchecked<'a, T, 2>> for View2<'a, T> {
    /// The start becomes the element its address reaches: an address wraps at 2^64 bytes,
    /// so `a[2**61]` of 8 byte elements is `a[0]` (see [`unchecked`]). A start that reaches
    /// no element of the array stays outside.
    fn from(view: Unchecked<'a, T, 2>) -> Self {
        let (memory, start, [rows, columns]) = view.parts();
        Self {
            memory,
            start: start & (u64::MAX >> T::SIZE_BITS),
            rows,
            columns,
        }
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
        let range = self.range().expect("the view is outside its array");
        &self.memory[range][row * self.columns + column]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plane_is_a_slab_of_the_array() {
        let array = NdArray::from_vec(&[2, 2, 3], (0..12_i64).collect()).unwrap();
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

    #[test]
    fn compiled_code_reads_a_plane_within_the_whole_array() {
        let array = NdArray::from_vec(&[2, 2, 3], (0..12_i64).collect()).unwrap();
        let plane = View2::plane(&array, 0).unchecked("plans");
        // Row 2 of the first plan is row 0 of the second.
        assert_eq!(plane.get([2_usize, 1]), Ok(7));
        assert!(plane.get([4_usize, 0]).is_err());
        let beyond = View2::plane_unchecked("plans", &array, 2_usize).unwrap();
        assert_eq!((beyond.rows(), beyond.columns()), (2, 3));
        assert!(beyond.unchecked("plans").get([0_usize, 0]).is_err());
        let last = View2::plane_unchecked("plans", &array, -1_i64).unwrap();
        assert_eq!(last.row(0), &[6, 7, 8]);
        let flat = NdArray::from_vec(&[2, 3], (0..6_i64).collect()).unwrap();
        assert!(View2::plane_unchecked("plans", &flat, 0_usize).is_err());
    }

    #[test]
    #[should_panic(expected = "the view is outside its array")]
    fn a_checked_read_of_a_plane_outside_panics() {
        let array = NdArray::from_vec(&[2, 2, 3], (0..12_i64).collect()).unwrap();
        let beyond = View2::plane_unchecked("plans", &array, 2_usize).unwrap();
        let _ = beyond[[0, 0]];
    }

    // `np.array_equal(a[0], a[1])` is true for `a = np.ones((2, 1, 1))`.
    #[test]
    fn views_are_equal_by_shape_and_elements() {
        let ones = NdArray::filled(&[2, 1, 1], 1.0);
        assert_eq!(View2::plane(&ones, 0), View2::plane(&ones, 1));
        let other = NdArray::filled(&[1, 1], 1.0);
        assert_eq!(View2::plane(&ones, 1), View2::of(&other));
        // What lies outside the view does not count, a NaN there neither.
        let array = NdArray::from_vec(&[2, 1, 2], vec![1.0, 2.0, f64::NAN, 4.0]).unwrap();
        assert_eq!(View2::plane(&array, 0), View2::new(&[1.0, 2.0], 1, 2));
        assert_ne!(View2::plane(&array, 0), View2::new(&[1.0, 2.0], 2, 1));
        assert_ne!(View2::plane(&array, 0), View2::new(&[1.0, 3.0], 1, 2));
        assert_ne!(View2::plane(&array, 1), View2::plane(&array, 1));
        let beyond = View2::plane_unchecked("a", &ones, 2_usize).unwrap();
        assert_ne!(beyond, beyond);
        let nothing = NdArray::<f64>::filled(&[2, 0, 3], 0.0);
        assert_eq!(View2::plane(&nothing, 0), View2::plane(&nothing, 1));
    }

    // `np.array_equal(a[2**61], a[0])` is true in compiled code for `a = np.ones((1, 1,
    // 1))` (measured on numba 0.68.1): 2^61 elements of 8 bytes are 2^64 bytes, and the
    // address wraps to the start of the array.
    #[test]
    fn a_plane_whose_address_wraps_is_the_plane_it_reaches() {
        let ones = NdArray::filled(&[1, 1, 1], 1.0);
        let wrapped = View2::plane_unchecked("a", &ones, 1_i64 << 61).unwrap();
        assert_eq!(wrapped.unchecked("a").get([0_usize, 0]), Ok(1.0));
        assert_eq!(wrapped, View2::plane(&ones, 0));
        assert_eq!(wrapped[[0, 0]], 1.0);
        assert_eq!(wrapped.row(0), &[1.0]);
        let planes = NdArray::from_vec(&[2, 1, 2], vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        let second = View2::plane_unchecked("a", &planes, (1_i64 << 60) + 1).unwrap();
        assert_eq!(second, View2::plane(&planes, 1));
        // 2^60 planes of one element are 2^63 bytes away: outside.
        let outside = View2::plane_unchecked("a", &ones, 1_i64 << 60).unwrap();
        assert_ne!(outside, outside);
        // One byte elements wrap at 2^64 of them, which no index reaches.
        let flags = NdArray::filled(&[1, 1, 1], true);
        let far = View2::plane_unchecked("a", &flags, 1_i64 << 61).unwrap();
        assert_ne!(far, far);
    }
}
