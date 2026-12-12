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

use eos_numeric::PyException;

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

impl PyException for SparseError {
    /// `ValueError` for the errors of scipy; `RuntimeError` for the two that are not
    /// scipy's, as [`crate::LinprogError::TooLarge`].
    fn class_name(&self) -> &'static str {
        match self {
            Self::IndexExceedsDimension { .. } | Self::NegativeIndex { .. } => "ValueError",
            Self::UnsupportedDuplicates { .. } | Self::TooLarge => "RuntimeError",
        }
    }
}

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
pub(crate) const HIGHS_INT_MAX: usize = i32::MAX as usize;

/// `presolve_substitution_maxfillin` (`highs/lp_data/HighsOptions.h`, default 10): the most
/// entries one substitution of presolve may add (`HPresolve.cpp:2513-2565, 5696-5704`).
/// A substitution removes a row and a column, so presolve adds at most this many entries
/// per row of the smaller dimension.
const PRESOLVE_FILL_PER_SUBSTITUTION: u128 = 10;

/// Refuses a program for which a size HiGHS computes in 32 bits from the rows, columns and
/// entries of the program can overflow. It allocates nothing; the caller runs it before it
/// builds anything for the program.
///
/// The arithmetic is done in 128 bits. With `R` rows, `C` columns and `E` entries, the
/// simplex sees at most `R` rows, `C` columns and `E' = E + 10 min(R, C)` entries (the
/// fill of presolve, [`PRESOLVE_FILL_PER_SUBSTITUTION`]). Two counts of the basis follow:
///
/// - `basis_matrix_limit_size` of `HFactor::setup` (`HFactor.cpp:248-255`), the size of
///   the buffers of the factor, is at most `E' + R`. The loop adds the columns of one
///   length as a whole before it tests whether it has counted `R` columns, so with
///   columns of equal length it counts every column: a dense 2 x 1300 matrix gives 2602,
///   not the 6 entries a basis of 2 rows can have.
/// - The entries of a true basis, which the synthetic ticks of `HFactor::buildSimple`
///   count, are at most `B = min(E', R²) + R`: at most `R` structural columns of at most
///   `R` entries each, and one entry for each slack.
///
/// Every one of these sizes must stay within `largest` (in `HighsInt`, signed):
///
/// | Expression | Where |
/// |---|---|
/// | `C + 1` | the column starts, `Highs.cpp:333` |
/// | `C + R` | variables and slacks, `HSimplex.cpp:39`, `HEkk.cpp:2551` |
/// | `R + 1001` | `HFactor.cpp:313-327` (`kUFactorExtraVectors + 1`) |
/// | `E' + R` | the entries of `[A I]`: IPX appends the identity in `ipm/ipx/model.cc:632-638` |
/// | `R + 6400`, `4 R`, `C + 6400`, `4 C` | `HVectorBase::setup` (`HVectorBase.cpp:30-31`) of the vectors of `HEkkDual.cpp:418-425` |
/// | `2 R` | `HFactor.cpp:244` |
/// | `E' + R`, `2 (E' + R)`, `3 (E' + R)`, `4 (E' + R)` | `basis_matrix_limit_size` and its multipliers of `HFactorConst.h`, `HFactor.cpp:258-335` |
/// | `60 B + 80 R` | `HFactor.cpp:687` |
/// | `2 B` | `mr_countX`, `HFactor.cpp:828-829` |
/// | `40 (2 R + 2 B) + 20 (2 B)` | `HFactor.cpp:865`; `nwork <= R`, `MCcountX` and `mr_countX` at most `2 B` |
/// | `5 R`, `80 R` | the parts of `HFactor.cpp:1444` and `1499` that do not depend on the fill |
///
/// A sum of terms that are not negative fits when the whole sum fits, so the parts of each
/// expression fit too. The check computes five expressions: `R + 6400`, `C + 6400`, `4 C`,
/// `4 (E' + R)` and `120 B + 80 R`. The others follow from them for every program:
///
/// - `E' + R`, `2 (E' + R)` and `3 (E' + R)` from `4 (E' + R)`;
/// - `2 R`, `4 R`, `5 R`, `80 R`, `2 B` and `60 B + 80 R` from `120 B + 80 R`;
/// - `R + 1001` from `R + 6400`, `C + 1` from `C + 6400`;
/// - `C + R` from `4 C` and `80 R` (`C + R <= largest / 4 + largest / 80`).
///
/// Which of the five decides depends on the shape: `4 (E' + R)` for a few dense rows (2 x
/// 1300), `120 B + 80 R` for many rows with few entries (44 x 1 at a limit of 10000),
/// `4 C` for many columns and no rows; `R + 6400` and `C + 6400` only for a limit below
/// 8534, which only tests use.
///
/// Not checked, because they depend on the fill of the LU factors, which is known only
/// during the solve: `(LcountX + u_countX) * 60` (`HFactor.cpp:1499`), `u_countX + 5 R`
/// (`1444`), `count_entry * 10` (`118`), the entries of the inverse
/// `l_start[R] + u_last_p[R - 1] + R` (`453`), and `R + 4 u_countX` and `R + 3 u_countX`
/// (`1477` and `1478`, only for the update methods PF and MPF; the simplex of scipy uses
/// FT). The factors of `R` rows have at most `R²` entries, so a program with at most 5981
/// rows cannot reach them (`60 * 5981² + 80 * 5981 < 2^31`).
///
/// `largest` is the largest size the solver holds, [`HIGHS_INT_MAX`] outside tests. It is
/// an argument so that a test can reach the limit with a small program: at the limit of
/// HiGHS a wrong check lets the caller allocate gigabytes.
///
/// # Errors
///
/// [`SparseError::TooLarge`].
pub(crate) fn check_sizes_within(
    rows: usize,
    columns: usize,
    entries: usize,
    largest: usize,
) -> Result<(), SparseError> {
    if rows > largest || columns > largest || entries > largest {
        return Err(SparseError::TooLarge);
    }
    // Each value is below 2^64, so no expression below comes near 2^128.
    let (r, c, e) = (rows as u128, columns as u128, entries as u128);
    let solver_entries = e + PRESOLVE_FILL_PER_SUBSTITUTION * r.min(c);
    // The buffers of the factor: `basis_matrix_limit_size <= E' + R`, `kPFEntriesMultiplier`
    // is 4. The entries of a true basis, for the ticks: `B = min(E', R²) + R`.
    let factor_buffer = solver_entries + r;
    let basis = solver_entries.min(r * r) + r;
    // The expressions that the others follow from (see above).
    let sizes = [
        r + 6400,
        c + 6400,
        4 * c,
        4 * factor_buffer,
        40 * (2 * r + 2 * basis) + 20 * (2 * basis),
    ];
    if sizes.iter().any(|&size| size > largest as u128) {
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
/// Both matrices must have the same number of columns, and the caller has checked the
/// sizes of the program with [`check_sizes_within`]: every row index and every start then
/// fits 32 bits.
pub(crate) fn vstack_to_csc(upper: &CsrMatrix, lower: &CsrMatrix) -> CscMatrix {
    let columns = upper.columns;
    let rows = upper.rows + lower.rows;
    let entries = upper.data.len() + lower.data.len();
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
                // Checked by the caller: every row index is below i32::MAX.
                indices[*place] = (offset + row) as i32;
                data[*place] = matrix.data[position];
                *place += 1;
            }
        }
    }
    CscMatrix {
        rows,
        columns,
        indptr: indptr.into_iter().map(|start| start as i32).collect(),
        indices,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::{CsrMatrix, HIGHS_INT_MAX, SparseError, check_sizes_within};

    #[test]
    fn a_dimension_beyond_32_bits_is_refused() {
        // Empty matrices: nothing of the size is allocated.
        assert_eq!(
            CsrMatrix::from_entries(&[], 0, 1_usize << 31),
            Err(SparseError::TooLarge)
        );
        assert!(CsrMatrix::from_entries(&[], 0, I32_MAX).is_ok());
    }

    #[test]
    fn the_check_does_not_overflow_itself() {
        assert_eq!(
            check_sizes_within(usize::MAX, usize::MAX, usize::MAX, I32_MAX),
            Err(SparseError::TooLarge)
        );
        assert_eq!(
            check_sizes_within(usize::MAX, usize::MAX, usize::MAX, usize::MAX),
            Err(SparseError::TooLarge)
        );
    }

    /// The largest size of HiGHS, written out: the tests do not take it from the code.
    const I32_MAX: usize = 2_147_483_647;

    #[test]
    fn the_production_limit_is_the_largest_highs_int() {
        // `HighsInt` is `int32_t` (`HConfig.h` without `HIGHSINT64`, checked by build.rs).
        assert_eq!(HIGHS_INT_MAX, I32_MAX);
    }

    #[test]
    fn sizes_that_highs_multiplies_are_refused() {
        // HVectorBase::setup forms `size * 4` for the rows: 4 * 536870912 is 2^31.
        assert_eq!(
            check_sizes_within(536_870_912, 2, 1_073_741_824, I32_MAX),
            Err(SparseError::TooLarge)
        );
        // A dense square program: entries + rows fits, four times it does not.
        assert_eq!(
            check_sizes_within(23_170, 23_170, 536_848_900, I32_MAX),
            Err(SparseError::TooLarge)
        );
        // The buffers of the factor: 4 * (1681 + 410 + 41) = 8528 is above 6400, as is
        // 4 B = 4 * (1681 + 41) = 6888 for a dense basis.
        assert_eq!(
            check_sizes_within(41, 41, 1681, 6400),
            Err(SparseError::TooLarge)
        );
    }

    #[test]
    fn the_documented_bound_passes() {
        // PORTING.md: every program with at most 536,870,911 columns and
        // entries + 12 * rows <= 17,895,697 passes.
        assert_eq!(
            check_sizes_within(0, 536_870_911, 17_895_697, I32_MAX),
            Ok(())
        );
        assert_eq!(
            check_sizes_within(1_491_308, 536_870_911, 1, I32_MAX),
            Ok(())
        );
        assert_eq!(
            check_sizes_within(0, 536_870_912, 0, I32_MAX),
            Err(SparseError::TooLarge)
        );
    }

    #[test]
    fn each_size_highs_computes_has_its_own_limit() {
        // Limits computed by hand for a solver whose largest size is 10000.
        let largest = 10_000;
        // No rows: `columns * 4` (HVectorBase::setup of the row of the pivot) decides.
        assert_eq!(check_sizes_within(0, 2500, 0, largest), Ok(()));
        assert_eq!(
            check_sizes_within(0, 2501, 0, largest),
            Err(SparseError::TooLarge)
        );
        // One column, no entries: the synthetic ticks of HFactor::buildKernel decide,
        // (num_row + nwork + MCcountX) * 40 + mr_countX * 20 with a basis matrix of at
        // most 10 + rows entries (10 the fill of one substitution of presolve):
        // 120 * (44 + 10) + 80 * 44 = 10000.
        assert_eq!(check_sizes_within(44, 1, 0, largest), Ok(()));
        assert_eq!(
            check_sizes_within(45, 1, 0, largest),
            Err(SparseError::TooLarge)
        );
        // One row and one column: a basis has at most 1 + 1 entries, so the entries count
        // only in the buffers of HFactor::setup, `4 (entries + fill + rows)`:
        // 4 * (2489 + 10 + 1) = 10000.
        assert_eq!(check_sizes_within(1, 1, 2489, largest), Ok(()));
        assert_eq!(
            check_sizes_within(1, 1, 2490, largest),
            Err(SparseError::TooLarge)
        );
        // `num_col + 6400` (HVectorBase::setup): 1 + 6400.
        assert_eq!(
            check_sizes_within(0, 1, 0, 6400),
            Err(SparseError::TooLarge)
        );
        assert_eq!(check_sizes_within(0, 1, 0, 6401), Ok(()));
        // `num_row + 6400`: 32 + 6400, where the ticks are 120 * 32 + 80 * 32 = 6400.
        assert_eq!(
            check_sizes_within(32, 0, 0, 6431),
            Err(SparseError::TooLarge)
        );
        assert_eq!(check_sizes_within(32, 0, 0, 6432), Ok(()));
    }

    #[test]
    fn columns_of_equal_length_count_whole_in_the_buffers_of_the_factor() {
        // HFactor::setup adds the columns of one length as a whole before it tests whether
        // it has counted as many as the rows (`HFactor.cpp:248-255`). For a dense 2 x 1300
        // matrix the vendored HiGHS computed basis_matrix_limit_size = 2602 and reserved
        // 4 * 2602 = 10408 for `pf_index` (`HFactor.cpp:334`), although a basis has at most
        // 2 * 2 + 2 = 6 entries. With the fill of presolve: 4 * (2600 + 20 + 2) = 10488.
        let largest = 10_000;
        assert_eq!(
            check_sizes_within(2, 1300, 2600, largest),
            Err(SparseError::TooLarge)
        );
        // The widest dense program of 2 rows that fits: 4 * (2478 + 20 + 2) = 10000.
        assert_eq!(check_sizes_within(2, 1239, 2478, largest), Ok(()));
        assert_eq!(
            check_sizes_within(2, 1240, 2480, largest),
            Err(SparseError::TooLarge)
        );
    }
}
