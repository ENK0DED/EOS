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
    /// indices of the HiGHS of the reference hold.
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
                "the matrix is too large for the 32 bit indices of HiGHS"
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
pub(crate) fn vstack_to_csc(
    upper: &CsrMatrix,
    lower: &CsrMatrix,
) -> Result<CscMatrix, SparseError> {
    let columns = upper.columns;
    let rows = upper.rows + lower.rows;
    let entries = upper.data.len() + lower.data.len();
    let limit = i32::MAX as usize;
    if rows > limit || columns > limit || entries > limit {
        return Err(SparseError::TooLarge);
    }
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
