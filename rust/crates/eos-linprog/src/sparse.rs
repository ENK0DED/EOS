//! The sparse matrices of `scipy.sparse` as the heat plan builds them and as
//! `scipy.optimize.linprog` passes them to HiGHS.
//!
//! Python sources (scipy 1.17.1): `scipy/sparse/_coo.py`, `_compressed.py`, `_construct.py`
//! and the C++ routines `coo_tocsr`, `csr_sort_indices` and `csr_sum_duplicates` of
//! `scipy/sparse/sparsetools`.
//!
//! The order of the stored entries is part of the result: HiGHS reads the columns in the
//! order it gets them, and another order of the same matrix can lead the simplex to another
//! vertex. Stored zeros are kept (scipy keeps them, HiGHS then drops them itself).

use std::fmt;

/// One entry of a matrix in coordinate form.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    /// Row of the entry.
    pub row: i64,
    /// Column of the entry.
    pub column: i64,
    /// Value of the entry.
    pub value: f64,
}

/// An error of building a sparse matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SparseError {
    /// `ValueError` of `scipy/sparse/_coo.py:_check`: an index is beyond the shape.
    /// `axis` is 0 for rows and 1 for columns.
    IndexExceedsDimension {
        /// 0 for rows, 1 for columns.
        axis: usize,
        /// The largest index of the axis.
        index: i64,
        /// The size of the axis.
        dimension: usize,
    },
    /// `ValueError` of `scipy/sparse/_coo.py:_check`: an index is negative.
    NegativeIndex {
        /// 0 for rows, 1 for columns.
        axis: usize,
        /// The smallest index of the axis.
        index: i64,
    },
    /// Not an error of scipy: a row with more than 16 entries names a column twice. scipy
    /// adds such entries in the order `std::sort` leaves them, which is not the order of
    /// the input for more than 16 entries. The heat plan has at most 5 entries per row and
    /// no column twice.
    UnsupportedDuplicates {
        /// The row with the duplicate.
        row: usize,
    },
    /// Not an error of scipy: the matrix has more rows, columns or entries than the 32 bit
    /// indices of the HiGHS of the reference hold, or the program is so large that a size
    /// HiGHS computes from its dimensions overflows 32 bits (see [`check_sizes_within`]).
    TooLarge,
}

impl fmt::Display for SparseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IndexExceedsDimension {
                axis,
                index,
                dimension,
            } => write!(
                formatter,
                "axis {axis} index {index} exceeds matrix dimension {dimension}"
            ),
            Self::NegativeIndex { axis, index } => {
                write!(formatter, "negative axis {axis} index: {index}")
            }
            Self::UnsupportedDuplicates { row } => write!(
                formatter,
                "row {row} has more than 16 entries and names a column twice; the order in \
                 which scipy adds such entries is not ported"
            ),
            Self::TooLarge => write!(
                formatter,
                "the program is too large for the 32 bit sizes of HiGHS"
            ),
        }
    }
}

impl std::error::Error for SparseError {}

/// Rows above this length are sorted by `std::sort` with a quicksort, shorter ones with an
/// insertion sort that keeps equal columns in their order (libstdc++ `_S_threshold`).
const INSERTION_SORT_LIMIT: usize = 16;

/// A matrix in compressed sparse row form with sorted columns and no column twice per row:
/// what `scipy.sparse.csr_matrix((data, (row, column)), shape=shape)` returns.
#[derive(Debug, Clone, PartialEq)]
pub struct CsrMatrix {
    rows: usize,
    columns: usize,
    indptr: Vec<usize>,
    indices: Vec<usize>,
    data: Vec<f64>,
}

impl CsrMatrix {
    /// Builds the matrix from entries in any order, as
    /// `scipy.sparse.csr_matrix((data, (row, column)), shape=(rows, columns))` does
    /// (`heatplan.py:_Rows.matrix`).
    ///
    /// The entries of a row are sorted by column; entries of the same row and column are
    /// added in the order of `entries`. Zeros are stored like other values.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of scipy for an index outside the shape, see [`SparseError`], and
    /// the two limits of this port.
    pub fn from_entries(
        entries: &[Entry],
        rows: usize,
        columns: usize,
    ) -> Result<Self, SparseError> {
        // _coo.py:_check: the largest and the smallest index of each axis, rows first.
        if !entries.is_empty() {
            for (axis, dimension) in [rows, columns].into_iter().enumerate() {
                let index = |entry: &Entry| if axis == 0 { entry.row } else { entry.column };
                let largest = entries.iter().map(index).fold(i64::MIN, i64::max);
                let smallest = entries.iter().map(index).fold(i64::MAX, i64::min);
                if u64::try_from(largest).is_ok_and(|largest| largest >= dimension as u64) {
                    return Err(SparseError::IndexExceedsDimension {
                        axis,
                        index: largest,
                        dimension,
                    });
                }
                if smallest < 0 {
                    return Err(SparseError::NegativeIndex {
                        axis,
                        index: smallest,
                    });
                }
            }
        }
        let limit = i32::MAX as usize;
        if rows > limit || columns > limit || entries.len() > limit {
            return Err(SparseError::TooLarge);
        }
        // sparsetools coo_tocsr: a counting sort by row that keeps the order of the input.
        let mut indptr = vec![0_usize; rows + 1];
        for entry in entries {
            indptr[entry.row as usize + 1] += 1;
        }
        for row in 0..rows {
            indptr[row + 1] += indptr[row];
        }
        let mut next = indptr.clone();
        let mut indices = vec![0_usize; entries.len()];
        let mut data = vec![0.0_f64; entries.len()];
        for entry in entries {
            let place = &mut next[entry.row as usize];
            indices[*place] = entry.column as usize;
            data[*place] = entry.value;
            *place += 1;
        }
        let mut matrix = Self {
            rows,
            columns,
            indptr,
            indices,
            data,
        };
        matrix.sum_duplicates()?;
        Ok(matrix)
    }

    /// `_compressed.py:sum_duplicates`: sorts the columns of every row and adds the entries
    /// of the same column (`csr_sort_indices`, `csr_sum_duplicates`).
    fn sum_duplicates(&mut self) -> Result<(), SparseError> {
        let mut pairs: Vec<(usize, f64)> = Vec::new();
        let mut kept = 0;
        let mut row_end = 0;
        for row in 0..self.rows {
            let row_start = row_end;
            row_end = self.indptr[row + 1];
            pairs.clear();
            pairs.extend(
                self.indices[row_start..row_end]
                    .iter()
                    .copied()
                    .zip(self.data[row_start..row_end].iter().copied()),
            );
            // The sort keeps entries of the same column in their order. `std::sort` does
            // so up to 16 entries; above, only rows without a column twice have one order.
            pairs.sort_by_key(|pair| pair.0);
            if pairs.len() > INSERTION_SORT_LIMIT
                && pairs.windows(2).any(|pair| pair[0].0 == pair[1].0)
            {
                return Err(SparseError::UnsupportedDuplicates { row });
            }
            let mut position = 0;
            while position < pairs.len() {
                let (column, mut value) = pairs[position];
                position += 1;
                while position < pairs.len() && pairs[position].0 == column {
                    value += pairs[position].1;
                    position += 1;
                }
                self.indices[kept] = column;
                self.data[kept] = value;
                kept += 1;
            }
            self.indptr[row + 1] = kept;
        }
        self.indices.truncate(kept);
        self.data.truncate(kept);
        Ok(())
    }

    /// Number of rows.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    #[must_use]
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// `indptr` of scipy: the entries of row `i` are `indptr[i]..indptr[i + 1]`.
    #[must_use]
    pub fn indptr(&self) -> &[usize] {
        &self.indptr
    }

    /// `indices` of scipy: the column of every stored entry.
    #[must_use]
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// `data` of scipy: the value of every stored entry.
    #[must_use]
    pub fn data(&self) -> &[f64] {
        &self.data
    }
}

/// The largest size HiGHS holds: `HighsInt` is 32 bits (`HConfig.h` without `HIGHSINT64`).
const HIGHS_INT_MAX: usize = i32::MAX as usize;

/// `kUFactorExtraVectors + 1` (`highs/util/HFactorConst.h`, `HFactor.cpp:319`): HFactor
/// reserves `num_row + kUFactorExtraVectors + 1` starts.
const FACTOR_EXTRA_STARTS: usize = 1001;

/// Refuses a program whose sizes overflow the 32 bit arithmetic of HiGHS, before anything
/// is allocated for it.
///
/// HiGHS computes, in `HighsInt`, from the dimensions of the program it is given:
/// `num_col + 1` (`Highs.cpp:333`, the column starts), `num_col + num_row` (the variables
/// and slacks of the simplex: `HSimplex.cpp:39`, `HEkk.cpp:2551`, `HighsSolution.cpp:241`;
/// the columns of IPX's `[A I]`, `ipx/model.cc:60`), `num_row + kUFactorExtraVectors + 1`
/// (`HFactor.cpp:319`) and the entries of `[A I]`, `entries + num_row` (`ipx/model.cc:60`;
/// `HFactor.cpp:453` counts as many). A program with `columns + rows + 1001` or
/// `entries + rows` above `i32::MAX` is refused: the reference has signed overflow there.
///
/// `largest` is the largest size the solver holds, [`HIGHS_INT_MAX`] outside tests. It is
/// an argument so that a test can reach the limit with a small program: at the limit of
/// HiGHS a wrong check lets the caller allocate 16 GB.
///
/// # Errors
///
/// [`SparseError::TooLarge`].
fn check_sizes_within(
    rows: usize,
    columns: usize,
    entries: usize,
    largest: usize,
) -> Result<(), SparseError> {
    let dimensions = columns
        .checked_add(rows)
        .and_then(|sum| sum.checked_add(FACTOR_EXTRA_STARTS));
    let elements = entries.checked_add(rows);
    if dimensions.is_none_or(|sum| sum > largest) || elements.is_none_or(|sum| sum > largest) {
        return Err(SparseError::TooLarge);
    }
    Ok(())
}

/// A matrix in compressed sparse column form with 32 bit indices, as HiGHS takes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CscMatrix {
    /// Number of rows.
    pub(crate) rows: usize,
    /// Number of columns.
    pub(crate) columns: usize,
    /// The entries of column `j` are `indptr[j]..indptr[j + 1]`.
    pub(crate) indptr: Vec<i32>,
    /// The row of every stored entry.
    pub(crate) indices: Vec<i32>,
    /// The value of every stored entry.
    pub(crate) data: Vec<f64>,
}

/// Stacks `upper` on `lower` and converts to compressed sparse column form: what
/// `_linprog_highs` computes with `csc_array(vstack((A_ub, A_eq)))` from the two matrices
/// `_clean_inputs` converted with `coo_array(A, dtype=float, copy=True)`.
///
/// The coordinate form lists `upper` row by row, then `lower`; `coo_tocsr` on the columns
/// keeps that order, so the rows of each column ascend and nothing is left to add.
/// Both matrices must have the same number of columns.
///
/// # Errors
///
/// [`SparseError::TooLarge`] for a program HiGHS cannot take ([`check_sizes_within`]),
/// before anything is allocated.
pub(crate) fn vstack_to_csc(
    upper: &CsrMatrix,
    lower: &CsrMatrix,
) -> Result<CscMatrix, SparseError> {
    vstack_to_csc_within(upper, lower, HIGHS_INT_MAX)
}

/// [`vstack_to_csc`] for a solver whose largest size is `largest`
/// ([`check_sizes_within`]).
fn vstack_to_csc_within(
    upper: &CsrMatrix,
    lower: &CsrMatrix,
    largest: usize,
) -> Result<CscMatrix, SparseError> {
    let columns = upper.columns;
    let rows = upper.rows + lower.rows;
    let entries = upper.data.len() + lower.data.len();
    check_sizes_within(rows, columns, entries, largest)?;
    let mut indptr = vec![0_usize; columns + 1];
    for &column in upper.indices.iter().chain(&lower.indices) {
        indptr[column + 1] += 1;
    }
    for column in 0..columns {
        indptr[column + 1] += indptr[column];
    }
    let mut next = indptr.clone();
    let mut indices = vec![0_i32; entries];
    let mut data = vec![0.0_f64; entries];
    for (matrix, offset) in [(upper, 0), (lower, upper.rows)] {
        for row in 0..matrix.rows {
            for position in matrix.indptr[row]..matrix.indptr[row + 1] {
                let place = &mut next[matrix.indices[position]];
                // Checked above: every row index is below i32::MAX.
                indices[*place] = (offset + row) as i32;
                data[*place] = matrix.data[position];
                *place += 1;
            }
        }
    }
    Ok(CscMatrix {
        rows,
        columns,
        indptr: indptr.into_iter().map(|start| start as i32).collect(),
        indices,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CsrMatrix, FACTOR_EXTRA_STARTS, HIGHS_INT_MAX, SparseError, check_sizes_within,
        vstack_to_csc_within,
    };

    #[test]
    fn a_dimension_beyond_32_bits_is_refused() {
        // Empty matrices: nothing of the size is allocated.
        assert_eq!(
            CsrMatrix::from_entries(&[], 0, 1_usize << 31),
            Err(SparseError::TooLarge)
        );
        assert!(CsrMatrix::from_entries(&[], 0, HIGHS_INT_MAX).is_ok());
    }

    #[test]
    fn the_sizes_highs_computes_stay_within_32_bits() {
        let columns = HIGHS_INT_MAX - FACTOR_EXTRA_STARTS - 5;
        assert_eq!(check_sizes_within(5, columns, 0, HIGHS_INT_MAX), Ok(()));
        assert_eq!(
            check_sizes_within(6, columns, 0, HIGHS_INT_MAX),
            Err(SparseError::TooLarge)
        );
        assert_eq!(
            check_sizes_within(5, columns + 1, 0, HIGHS_INT_MAX),
            Err(SparseError::TooLarge)
        );
        assert_eq!(
            check_sizes_within(5, 0, HIGHS_INT_MAX - 5, HIGHS_INT_MAX),
            Ok(())
        );
        assert_eq!(
            check_sizes_within(5, 0, HIGHS_INT_MAX - 4, HIGHS_INT_MAX),
            Err(SparseError::TooLarge)
        );
        assert_eq!(
            check_sizes_within(usize::MAX, usize::MAX, usize::MAX, HIGHS_INT_MAX),
            Err(SparseError::TooLarge)
        );
    }

    #[test]
    fn a_program_too_large_for_the_solver_is_refused_before_it_is_built() {
        // Each part fits the limit, the program does not: columns + rows + 1001 is above
        // it. With the limit of HiGHS a wrong check would let this test allocate 16 GB,
        // so the limit is a small one here; the check is tested at the real one above.
        let largest = 2 * FACTOR_EXTRA_STARTS;
        let columns = largest - FACTOR_EXTRA_STARTS;
        let upper = CsrMatrix::from_entries(&[], 0, columns).expect("an empty matrix");
        let lower = CsrMatrix::from_entries(&[], 1, columns).expect("an empty matrix");
        assert_eq!(
            vstack_to_csc_within(&upper, &lower, largest),
            Err(SparseError::TooLarge)
        );
        let fits = vstack_to_csc_within(&upper, &upper, largest).expect("a program that fits");
        assert_eq!((fits.rows, fits.columns), (0, columns));
        assert_eq!(fits.indptr, vec![0; columns + 1]);
    }
}
