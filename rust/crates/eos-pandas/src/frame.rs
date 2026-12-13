//! `pandas.DataFrame`: columns, blocks, `pd.concat(axis=1)` and the reductions along rows
//! (`axis=1`) the reference uses.

use eos_numeric::{NdArray, np};

use crate::column::{Column, Dtype};
use crate::error::Error;
use crate::index::Index;
use crate::scalar::Scalar;
use crate::series::{Series, nargsort};

/// A block of pandas' `BlockManager`: columns of one dtype that pandas keeps in one
/// two-dimensional array of `columns x rows`.
///
/// The blocks decide the results of reductions along rows: pandas reduces each block on
/// its own and numpy adds the values in the order their memory gives (`rust/PORTING.md`,
/// "Reductions along rows").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The positions of its columns in the frame (`mgr_locs`), in the order of the rows
    /// of the block's array.
    pub columns: Vec<usize>,
    /// The strides of the block's array in elements: between two of its rows (columns of
    /// the frame) and between two of its columns (rows of the frame). A block in C order
    /// has `[rows, 1]`, the block of a transposed frame `[1, columns]`. For a column of
    /// `str` (pandas keeps it in a one-dimensional array) the strides are not read.
    pub strides: [isize; 2],
}

/// A DataFrame: an index, column labels, one column of values per label, and the blocks
/// that pandas would hold them in.
///
/// The fields are private so that the lengths and the blocks always fit the columns.
#[derive(Clone, Debug, PartialEq)]
pub struct DataFrame {
    index: Index,
    columns: Index,
    data: Vec<Column>,
    blocks: Vec<Block>,
}

/// A reduction along the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowReduction {
    /// `sum(axis=1)`.
    Sum,
    /// `mean(axis=1)`.
    Mean,
    /// `max(axis=1)`.
    Max,
    /// `min(axis=1)`.
    Min,
}

/// Returns the strides in elements of a block of `columns x rows` in C order.
fn c_strides(rows: usize) -> [isize; 2] {
    [isize::try_from(rows).unwrap_or(isize::MAX), 1]
}

impl DataFrame {
    /// Returns a DataFrame of columns with one index, as `pd.DataFrame(dict_of_columns)`,
    /// `pd.DataFrame.from_records` and `pd.DataFrame(list_of_dicts)` build it: the
    /// columns are consolidated (`_form_blocks`), one block in C order per numpy dtype in
    /// the order the dtypes first appear, holding its columns in their order; each `str`
    /// column is a block of its own.
    ///
    /// # Errors
    ///
    /// `ValueError` if a column has another length than the index or the labels another
    /// number than the columns.
    pub fn new(index: Index, columns: Index, data: Vec<Column>) -> Result<Self, Error> {
        let strides = c_strides(index.len());
        let mut blocks: Vec<(Dtype, Block)> = Vec::new();
        for (position, column) in data.iter().enumerate() {
            let dtype = column.dtype();
            let shared = dtype != Dtype::Str;
            match blocks.iter_mut().find(|(d, _)| shared && *d == dtype) {
                Some((_, block)) => block.columns.push(position),
                None => blocks.push((
                    dtype,
                    Block {
                        columns: vec![position],
                        strides,
                    },
                )),
            }
        }
        let blocks = blocks.into_iter().map(|(_, block)| block).collect();
        Self::from_blocks(index, columns, data, blocks)
    }

    /// Returns a DataFrame with the blocks given, e.g. those of a frame that pandas built
    /// by assigning columns one by one (a block per column) or by selecting columns of
    /// another frame (a view with a step).
    ///
    /// # Errors
    ///
    /// `ValueError` if a column has another length than the index, the labels another
    /// number than the columns, the blocks do not hold each column once, or a block holds
    /// columns of different dtypes or several `str` columns.
    pub fn from_blocks(
        index: Index,
        columns: Index,
        data: Vec<Column>,
        blocks: Vec<Block>,
    ) -> Result<Self, Error> {
        if columns.len() != data.len() {
            return Err(Error::Value(format!(
                "{} columns passed, passed data had {} columns",
                columns.len(),
                data.len()
            )));
        }
        if let Some(c) = data.iter().find(|c| c.len() != index.len()) {
            return Err(Error::Value(format!(
                "Length of values ({}) does not match length of index ({})",
                c.len(),
                index.len()
            )));
        }
        let mut placed = vec![0_usize; data.len()];
        for block in &blocks {
            let mut dtypes = block
                .columns
                .iter()
                .map(|&c| data.get(c).map(Column::dtype));
            let first = dtypes.next().flatten();
            if first.is_none()
                || dtypes.any(|d| d != first)
                || (first == Some(Dtype::Str) && block.columns.len() > 1)
            {
                return Err(Error::Value(format!(
                    "the block of the columns {:?} does not hold columns of one dtype",
                    block.columns
                )));
            }
            for &c in &block.columns {
                if let Some(count) = placed.get_mut(c) {
                    *count = count.saturating_add(1);
                }
            }
        }
        if placed.iter().any(|&count| count != 1) {
            return Err(Error::Value(
                "the blocks do not hold each column once".to_owned(),
            ));
        }
        Ok(Self {
            index,
            columns,
            data,
            blocks,
        })
    }

    /// Returns the row labels.
    #[must_use]
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// Returns the column labels.
    #[must_use]
    pub fn columns(&self) -> &Index {
        &self.columns
    }

    /// Returns the columns, in the order of the labels.
    #[must_use]
    pub fn data(&self) -> &[Column] {
        &self.data
    }

    /// Returns the blocks, in pandas' order.
    #[must_use]
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Returns `frame[label]`: the column as a Series named by its label.
    ///
    /// # Errors
    ///
    /// `KeyError(label)`; [`Error::NotPorted`] for a label that occurs more than once
    /// (pandas returns a DataFrame).
    pub fn column(&self, label: &Scalar) -> Result<Series, Error> {
        let found = self.columns.positions(label);
        match found.as_slice() {
            [] => Err(Error::key(&label.repr())),
            [c] => Ok(Series {
                values: self
                    .data
                    .get(*c)
                    .cloned()
                    .unwrap_or(Column::Float64(Vec::new())),
                index: self.index.clone(),
                name: self.columns.label(*c)?,
                // The column is a view of a row of its block: the step between two rows
                // of the frame. A `str` block holds a one-dimensional array.
                stride: match self.data.get(*c) {
                    Some(Column::Str(_)) | None => 1,
                    Some(_) => self
                        .blocks
                        .iter()
                        .find(|block| block.columns.contains(c))
                        .map_or(1, |block| block.strides[1]),
                },
            }),
            _ => Err(Error::NotPorted(
                "a column label that occurs more than once".to_owned(),
            )),
        }
    }

    /// Returns `DataFrame.isna()`: a bool frame with the blocks of this one, each array
    /// in the order of the memory of the block (numpy's `order="K"` of `np.isnan`).
    #[must_use]
    pub fn isna(&self) -> Self {
        self.map_columns(|c| Column::Bool(c.na_mask()))
    }

    /// Returns `DataFrame.notna()`, see [`DataFrame::isna`].
    #[must_use]
    pub fn notna(&self) -> Self {
        self.map_columns(|c| Column::Bool(c.na_mask().iter().map(|m| !m).collect()))
    }

    /// Returns the frame with every column replaced by a numpy column of the same
    /// length, each block a new array in the order of its memory.
    fn map_columns(&self, f: impl Fn(&Column) -> Column) -> Self {
        let rows = self.index.len();
        let blocks = self
            .blocks
            .iter()
            .map(|block| {
                let [between_columns, between_rows] = block.strides;
                let first = block.columns.first().and_then(|&c| self.data.get(c));
                let fortran = first.map(Column::dtype) != Some(Dtype::Str)
                    && block.columns.len() > 1
                    && rows > 1
                    && between_columns.unsigned_abs() < between_rows.unsigned_abs();
                let strides = if fortran {
                    [
                        1,
                        isize::try_from(block.columns.len()).unwrap_or(isize::MAX),
                    ]
                } else {
                    c_strides(rows)
                };
                Block {
                    columns: block.columns.clone(),
                    strides,
                }
            })
            .collect();
        Self {
            index: self.index.clone(),
            columns: self.columns.clone(),
            data: self.data.iter().map(f).collect(),
            blocks,
        }
    }

    /// Returns the values of a block of int64 columns converted to float64, as an array of
    /// `columns x rows`.
    fn block_as_floats(&self, block: &Block) -> Result<NdArray<f64>, Error> {
        let mut flat = Vec::with_capacity(block.columns.len().saturating_mul(self.index.len()));
        for &c in &block.columns {
            match self.data.get(c) {
                #[allow(clippy::cast_precision_loss)]
                Some(Column::Int64(v)) => flat.extend(v.iter().map(|&x| x as f64)),
                _ => return Err(Error::NotPorted("a block of other columns".to_owned())),
            }
        }
        NdArray::from_vec(&[block.columns.len(), self.index.len()], flat)
            .map_err(|e| Error::NotPorted(format!("array of a block: {e}")))
    }

    /// Returns the float64 values of a block as its array (`columns x rows`).
    fn block_array(&self, block: &Block) -> Result<NdArray<f64>, Error> {
        let mut flat = Vec::with_capacity(block.columns.len().saturating_mul(self.index.len()));
        for &c in &block.columns {
            match self.data.get(c) {
                Some(Column::Float64(v)) => flat.extend_from_slice(v),
                other => {
                    return Err(Error::NotPorted(format!(
                        "reductions along rows of {} columns",
                        other.map_or_else(|| "missing".to_owned(), |c| c.dtype().name())
                    )));
                }
            }
        }
        NdArray::from_vec(&[block.columns.len(), self.index.len()], flat)
            .map_err(|e| Error::NotPorted(format!("array of a block: {e}")))
    }

    /// Returns `DataFrame.sum(axis=1)`, `mean`, `max` or `min` of float64 columns, a
    /// float64 Series with the index and no name, by the path pandas 3.1.1 takes
    /// (`DataFrame._reduce`):
    ///
    /// - One block: `nanops` on the block along its axis 0, except `sum` and `mean` of
    ///   fewer than 6 rows, which reduce the transposed frame (`df.T`, the block's array
    ///   as a transposed view) along its axis 1.
    /// - Several blocks (`_reduce_axis1`): each block reduced along its axis 0 on its own
    ///   (`nansum` for `sum` and `mean`, `np.fmax.reduce` or `np.fmin.reduce` for `max` and
    ///   `min`, `np.maximum` and `np.minimum` with `skipna=False`), the results combined
    ///   block after block; then rows with fewer than `min_count` values present are NaN,
    ///   and the mean is the sum over the count present (NaN for none).
    ///
    /// `nanops` replaces NaN by 0 (sum, mean) or by `-inf`/`+inf` (max, min) in a copy in C
    /// order when the array holds a NaN and `skipna` is true, which changes the order of the
    /// additions; a row of no value present is NaN for max and min. numpy reduces each
    /// array in the order of its memory ([`np::reduce_axis`]).
    ///
    /// `mean` also takes int64 and bool columns: several blocks go through
    /// `_reduce_axis1`, which first converts each block to float64 (`astype`, the layout
    /// kept) and then reduces it like a float64 block. One block of int64 is `nanmean` of
    /// the block, `values.sum(axis, dtype=float64)`: numpy converts each value to float64
    /// as it adds, in the order of the block's memory, so the port reduces the block
    /// converted to float64 with the block's own strides like a float64 block (along its
    /// axis 0, or the transposed frame for fewer than 6 rows): `[1e16, 1, -1e16]` gives
    /// `0.0`. One block of bool is its int64 sum over the number of columns. Without rows
    /// the mean is an empty float64 Series (`_reduce(axis=0).iloc[:0]`).
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for frames with columns that are not float64 (for `mean`: not
    /// float64, int64 or bool) and frames without columns.
    pub fn reduce_rows(
        &self,
        how: RowReduction,
        skipna: bool,
        min_count: usize,
    ) -> Result<Series, Error> {
        let rows = self.index.len();
        if self.data.is_empty() {
            return Err(Error::NotPorted(
                "reductions of a frame without columns".to_owned(),
            ));
        }
        let numeric = self
            .data
            .iter()
            .all(|c| matches!(c, Column::Float64(_) | Column::Int64(_) | Column::Bool(_)));
        let float = self.data.iter().all(|c| matches!(c, Column::Float64(_)));
        let int_block =
            matches!(self.data.as_slice(), [Column::Int64(_), ..]) && self.blocks.len() == 1;
        if how == RowReduction::Mean && numeric && !float && (rows == 0 || !int_block) {
            let values = if rows == 0 {
                Vec::new()
            } else {
                self.mean_rows_of_numbers(skipna)?
            };
            return Ok(Series {
                values: Column::Float64(values),
                index: self.index.clone(),
                name: Scalar::None,
                stride: 1,
            });
        }
        let arrays = self
            .blocks
            .iter()
            .map(|block| {
                // One int64 block of a mean: converted to float64 as numpy adds it, in
                // the order of the block's own memory.
                let array = if how == RowReduction::Mean && int_block {
                    self.block_as_floats(block)?
                } else {
                    self.block_array(block)?
                };
                Ok((array, block.strides))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let values = if rows == 0 {
            Vec::new()
        } else if let [(array, strides)] = arrays.as_slice() {
            if matches!(how, RowReduction::Sum | RowReduction::Mean) && rows < 6 {
                let transposed = transpose(array)?;
                nanops(
                    how,
                    &transposed,
                    [strides[1], strides[0]],
                    1,
                    skipna,
                    min_count,
                )?
            } else {
                nanops(how, array, *strides, 0, skipna, min_count)?
            }
        } else {
            reduce_blocks(how, &arrays, rows, skipna, min_count)?
        };
        Ok(Series {
            values: Column::Float64(values),
            index: self.index.clone(),
            name: Scalar::None,
            stride: 1,
        })
    }

    /// Returns `mean(axis=1)` of a frame of float64, int64 and bool columns, not all
    /// float64, with at least one row (see [`Self::reduce_rows`]).
    fn mean_rows_of_numbers(&self, skipna: bool) -> Result<Vec<f64>, Error> {
        let rows = self.index.len();
        if let [block] = self.blocks.as_slice() {
            // `nanmean` of one bool block: the sum in int64 (exact), over the number of
            // columns.
            let mut sums = vec![0_u64; rows];
            for &c in &block.columns {
                let Some(Column::Bool(v)) = self.data.get(c) else {
                    return Err(Error::NotPorted("a block of other columns".to_owned()));
                };
                for (sum, &b) in sums.iter_mut().zip(v) {
                    *sum = sum.saturating_add(u64::from(b));
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let count = block.columns.len() as f64;
            #[allow(clippy::cast_precision_loss)]
            return Ok(sums.into_iter().map(|s| s as f64 / count).collect());
        }
        // `_reduce_axis1`: every block cast to float64 first, keeping its layout.
        let arrays = self
            .blocks
            .iter()
            .map(|block| {
                let mut flat = Vec::with_capacity(block.columns.len().saturating_mul(rows));
                for &c in &block.columns {
                    match self.data.get(c) {
                        Some(Column::Float64(v)) => flat.extend_from_slice(v),
                        #[allow(clippy::cast_precision_loss)]
                        Some(Column::Int64(v)) => flat.extend(v.iter().map(|&x| x as f64)),
                        Some(Column::Bool(v)) => {
                            flat.extend(v.iter().map(|&b| f64::from(u8::from(b))))
                        }
                        _ => return Err(Error::NotPorted("a block of other columns".to_owned())),
                    }
                }
                let array = NdArray::from_vec(&[block.columns.len(), rows], flat)
                    .map_err(|e| Error::NotPorted(format!("array of a block: {e}")))?;
                let strides = if matches!(
                    self.data.get(block.columns.first().copied().unwrap_or(0)),
                    Some(Column::Float64(_))
                ) {
                    block.strides
                } else {
                    cast_strides(block.strides, block.columns.len(), rows)
                };
                Ok((array, strides))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        reduce_blocks(RowReduction::Mean, &arrays, rows, skipna, 0)
    }

    /// Returns `DataFrame.sort_values(by, ascending)` of one label with the defaults
    /// `kind="quicksort"` and `na_position="last"`.
    ///
    /// The values sorted are those of the column `by`, or of the index if `by` is its
    /// name and no column (`_get_label_or_level_values`), ordered by `nargsort` as
    /// [`Series::sort_values`] orders them: numpy's quicksort, which leaves equal values
    /// in its own order, missing values last. If that order is every row in its order the
    /// frame is returned as it is, blocks and memory included (`is_range_indexer`);
    /// otherwise every block takes the rows (`take_nd`): a block in Fortran order keeps
    /// it, every other block becomes a new array in C order, and the index takes the
    /// labels.
    ///
    /// # Errors
    ///
    /// `KeyError(by)`; `ValueError("The column label 'a' is not unique.")`;
    /// `ValueError("'k' is both an index level and a column label, which is
    /// ambiguous.")`; the errors of [`Series::sort_values`] for values that do not
    /// compare.
    pub fn sort_values(&self, by: &Scalar, ascending: bool) -> Result<Self, Error> {
        let shown = match by {
            Scalar::Str(text) => text.clone(),
            other => other.repr(),
        };
        let index_level = !matches!(by, Scalar::None) && self.index.name.py_eq(by);
        let found = self.columns.positions(by);
        let values = match found.as_slice() {
            [] if index_level => self.index.column(),
            [] => return Err(Error::key(&by.repr())),
            _ if index_level => return Err(crate::groupby::ambiguous(by)),
            [c] => self
                .data
                .get(*c)
                .cloned()
                .unwrap_or(Column::Float64(Vec::new())),
            _ => {
                return Err(Error::Value(format!(
                    "The column label '{shown}' is not unique."
                )));
            }
        };
        let order = nargsort(&values, ascending)?;
        if order.iter().enumerate().all(|(i, &p)| i == p) {
            return Ok(self.clone());
        }
        Ok(self.take_rows(&order))
    }

    /// Returns the rows at `positions`, which the caller checked are rows of the frame,
    /// as `BlockManager.take` makes them: each block keeps its columns; one in Fortran
    /// order becomes a new array in Fortran order, every other one in C order.
    fn take_rows(&self, positions: &[usize]) -> Self {
        let blocks = self
            .blocks
            .iter()
            .map(|block| {
                let width = block.columns.len();
                let wide = isize::try_from(width).unwrap_or(isize::MAX);
                // numpy's flag ignores the stride of an axis of length 1: a block of one
                // column is in Fortran order (its strides along that axis are not read,
                // so this changes no result). A frame of one row is never taken here: its
                // order is every row in its order.
                let fortran = (width <= 1 || block.strides[0] == 1) && block.strides[1] == wide;
                Block {
                    columns: block.columns.clone(),
                    strides: if fortran {
                        [1, wide]
                    } else {
                        c_strides(positions.len())
                    },
                }
            })
            .collect();
        Self {
            index: self.index.take_in_range(positions),
            columns: self.columns.clone(),
            data: self
                .data
                .iter()
                .map(|column| column.take_in_range(positions))
                .collect(),
            blocks,
        }
    }

    /// Returns `DataFrame.all(axis=1)` or `any(axis=1)` of bool columns, a bool Series
    /// with the index and no name. Without columns `all` is true and `any` false.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for columns that are not bool.
    pub fn all_any_rows(&self, all: bool) -> Result<Series, Error> {
        let mut values = vec![all; self.index.len()];
        for column in &self.data {
            let Column::Bool(v) = column else {
                return Err(Error::NotPorted(
                    "all/any along rows of columns that are not bool".to_owned(),
                ));
            };
            for (value, &b) in values.iter_mut().zip(v) {
                *value = if all { *value && b } else { *value || b };
            }
        }
        Ok(Series {
            values: Column::Bool(values),
            index: self.index.clone(),
            name: Scalar::None,
            stride: 1,
        })
    }
}

/// Returns the transpose of a two-dimensional array, in the order of its index.
fn transpose(array: &NdArray<f64>) -> Result<NdArray<f64>, Error> {
    let &[rows, columns] = array.shape() else {
        return Err(Error::NotPorted("an array of more dimensions".to_owned()));
    };
    let data = array.as_slice();
    let flat = (0..columns)
        .flat_map(|c| (0..rows).map(move |r| flat_at(data, r, columns, c).copied()))
        .collect::<Option<Vec<f64>>>()
        .ok_or_else(|| Error::NotPorted("a short array".to_owned()))?;
    NdArray::from_vec(&[columns, rows], flat)
        .map_err(|e| Error::NotPorted(format!("array of a block: {e}")))
}

/// Returns strides in elements of float64 as numpy's strides in bytes.
fn bytes(strides: [isize; 2]) -> [isize; 2] {
    strides.map(|s| s.saturating_mul(8))
}

/// Returns `ufunc.reduce(array, axis)` in the layout of `strides`.
fn reduce(
    array: &NdArray<f64>,
    strides: [isize; 2],
    axis: usize,
    ufunc: np::AxisUfunc,
) -> Result<Vec<f64>, Error> {
    np::reduce_axis(array, &bytes(strides), axis, ufunc).map_err(|e| match e {
        np::AxisReduceError::NoIdentity(_) => Error::Value(e.to_string()),
        other => Error::NotPorted(other.to_string()),
    })
}

/// Returns the strides (in elements) of `block.astype(float64)` of a block of `columns x
/// rows` with `strides`: numpy's order "K" keeps the order of the axes by stride in a new
/// contiguous array, C order for equal strides.
fn cast_strides(strides: [isize; 2], columns: usize, rows: usize) -> [isize; 2] {
    let fortran = strides[0].unsigned_abs() < strides[1].unsigned_abs();
    if fortran {
        [1, isize::try_from(columns).unwrap_or(isize::MAX)]
    } else {
        [isize::try_from(rows).unwrap_or(isize::MAX), 1]
    }
}

/// Returns the count of values present along `axis` of an array, per result.
fn present(array: &NdArray<f64>, axis: usize) -> Vec<usize> {
    let (&rows, &columns) = match array.shape() {
        [rows, columns] => (rows, columns),
        _ => (&0, &0),
    };
    let data = array.as_slice();
    let is_present = |r: usize, c: usize| flat_at(data, r, columns, c).is_some_and(|x| !x.is_nan());
    if axis == 0 {
        (0..columns)
            .map(|c| (0..rows).filter(|&r| is_present(r, c)).count())
            .collect()
    } else {
        (0..rows)
            .map(|r| (0..columns).filter(|&c| is_present(r, c)).count())
            .collect()
    }
}

/// Returns the array `nanops` reduces: with NaN replaced by `fill` in a copy in C order
/// if `skipna` and the array holds a NaN (`_get_values`), else the array as it is.
fn filled(
    array: &NdArray<f64>,
    strides: [isize; 2],
    skipna: bool,
    fill: f64,
) -> Result<(NdArray<f64>, [isize; 2]), Error> {
    let data = array.as_slice();
    if !(skipna && data.iter().any(|x| x.is_nan())) {
        return Ok((array.clone(), strides));
    }
    let copy: Vec<f64> = data
        .iter()
        .map(|&x| if x.is_nan() { fill } else { x })
        .collect();
    let columns = array.shape().get(1).copied().unwrap_or(0);
    let copy = NdArray::from_vec(array.shape(), copy)
        .map_err(|e| Error::NotPorted(format!("array of a block: {e}")))?;
    Ok((copy, [isize::try_from(columns).unwrap_or(isize::MAX), 1]))
}

/// Returns `nanops.nansum`, `nanmean`, `nanmax` or `nanmin` of a float64 array along
/// `axis`, with `min_count` for the sum.
fn nanops(
    how: RowReduction,
    array: &NdArray<f64>,
    strides: [isize; 2],
    axis: usize,
    skipna: bool,
    min_count: usize,
) -> Result<Vec<f64>, Error> {
    let length = array.shape().get(axis).copied().unwrap_or(0);
    let counts: Vec<usize> = if skipna {
        present(array, axis)
    } else {
        vec![
            length;
            array
                .shape()
                .get(usize::from(axis == 0))
                .copied()
                .unwrap_or(0)
        ]
    };
    let (ufunc, fill) = match how {
        RowReduction::Sum | RowReduction::Mean => (np::AxisUfunc::Add, 0.0),
        RowReduction::Max => (np::AxisUfunc::Maximum, f64::NEG_INFINITY),
        RowReduction::Min => (np::AxisUfunc::Minimum, f64::INFINITY),
    };
    let (values, strides) = filled(array, strides, skipna, fill)?;
    let reduced = reduce(&values, strides, axis, ufunc)?;
    Ok(reduced
        .into_iter()
        .zip(counts)
        .map(|(value, count)| match how {
            RowReduction::Sum if min_count > 0 && count < min_count => f64::NAN,
            RowReduction::Sum => value,
            #[allow(clippy::cast_precision_loss)]
            RowReduction::Mean if count > 0 => value / count as f64,
            RowReduction::Mean => f64::NAN,
            RowReduction::Max | RowReduction::Min if skipna && count == 0 => f64::NAN,
            RowReduction::Max | RowReduction::Min => value,
        })
        .collect())
}

/// Returns `DataFrame._reduce_axis1` of float64 blocks: each block reduced along its axis
/// 0, the results combined in the order of the blocks.
fn reduce_blocks(
    how: RowReduction,
    arrays: &[(NdArray<f64>, [isize; 2])],
    rows: usize,
    skipna: bool,
    min_count: usize,
) -> Result<Vec<f64>, Error> {
    let mut result: Option<Vec<f64>> = None;
    let mut counts = vec![0_usize; rows];
    for (array, strides) in arrays {
        let middle = match how {
            RowReduction::Sum | RowReduction::Mean => {
                nanops(RowReduction::Sum, array, *strides, 0, skipna, 0)?
            }
            RowReduction::Max | RowReduction::Min => {
                let ufunc = match (how, skipna) {
                    (RowReduction::Max, true) => np::AxisUfunc::Fmax,
                    (RowReduction::Max, false) => np::AxisUfunc::Maximum,
                    (_, true) => np::AxisUfunc::Fmin,
                    (_, false) => np::AxisUfunc::Minimum,
                };
                reduce(array, *strides, 0, ufunc)?
            }
        };
        let block_counts = if skipna {
            present(array, 0)
        } else {
            vec![array.shape().first().copied().unwrap_or(0); rows]
        };
        for (count, add) in counts.iter_mut().zip(block_counts) {
            *count = count.saturating_add(add);
        }
        result = Some(match result {
            None => middle,
            Some(before) => combine(how, skipna, &before, &middle)?,
        });
    }
    let result = result.unwrap_or_default();
    Ok(match how {
        RowReduction::Sum if min_count > 0 => result
            .into_iter()
            .zip(counts)
            .map(|(value, count)| if count < min_count { f64::NAN } else { value })
            .collect(),
        #[allow(clippy::cast_precision_loss)]
        RowReduction::Mean => result
            .into_iter()
            .zip(counts)
            .map(|(value, count)| {
                if count == 0 {
                    f64::NAN
                } else {
                    value / count as f64
                }
            })
            .collect(),
        _ => result,
    })
}

/// Returns `ufunc(before, middle)` of two arrays of block results.
fn combine(
    how: RowReduction,
    skipna: bool,
    before: &[f64],
    middle: &[f64],
) -> Result<Vec<f64>, Error> {
    let pairs = before.iter().zip(middle);
    let combined = match (how, skipna) {
        (RowReduction::Sum | RowReduction::Mean, _) => Some(pairs.map(|(a, b)| a + b).collect()),
        (RowReduction::Max, true) => np::fmax_arrays(before, middle),
        (RowReduction::Min, true) => np::fmin_arrays(before, middle),
        (RowReduction::Max, false) => Some(pairs.map(|(&a, &b)| np::maximum(a, b)).collect()),
        (RowReduction::Min, false) => Some(pairs.map(|(&a, &b)| np::minimum(a, b)).collect()),
    };
    combined.ok_or_else(|| Error::NotPorted("block results of different lengths".to_owned()))
}

/// Returns `pd.concat(series, axis=1, join=join)`: one column per Series, labelled by
/// its name, an unnamed Series by the count of the unnamed ones before it (`["x", 0]`,
/// dtype object), a `RangeIndex` if no Series has a name.
///
/// The index is [`crate::setops::combined_index`] of the distinct index objects: the
/// same `&Series` passed twice holds one index object, as in pandas. Each Series is
/// reindexed to it (NaN where a label is missing, int64 becoming float64).
///
/// # Errors
///
/// `ValueError("No objects to concatenate")`; `ValueError("cannot reindex on an axis
/// with duplicate labels")` for a Series whose labels repeat and differ from the
/// combined index (an inner join of equal indexes that repeat, unless they share one
/// `_id`: the same Series twice, a Series and its clone); [`Error::NotPorted`] for the paths `combined_index` does not hold.
pub fn concat_axis1(series: &[&Series], inner: bool) -> Result<DataFrame, Error> {
    if series.is_empty() {
        return Err(Error::Value("No objects to concatenate".to_owned()));
    }
    // `_get_distinct_objs`: an index of one `_id` counts once (the same Series twice, a
    // Series and its copy).
    let mut distinct: Vec<&Index> = Vec::new();
    for s in series {
        if !distinct.iter().any(|seen| seen.is_(&s.index)) {
            distinct.push(&s.index);
        }
    }
    let index = crate::setops::combined_index(&distinct, inner)?;
    let mut data = Vec::with_capacity(series.len());
    for s in series {
        data.push(s.reindex(&index, false, None, None)?.values);
    }
    // `concat` builds the frame from the arrays without consolidating them: one block per
    // Series, in their order.
    let rows = isize::try_from(index.len()).unwrap_or(isize::MAX);
    let blocks = (0..data.len())
        .map(|c| Block {
            columns: vec![c],
            strides: [rows, 1],
        })
        .collect();
    // `_Concatenator._get_concat_axis`: an unnamed Series is named by the count of the
    // unnamed ones before it.
    let mut unnamed = 0_i64;
    let names: Vec<Scalar> = series
        .iter()
        .map(|s| match &s.name {
            Scalar::None => {
                let name = Scalar::Int(unnamed);
                unnamed = unnamed.saturating_add(1);
                name
            }
            name => name.clone(),
        })
        .collect();
    let columns = if series.iter().all(|s| matches!(s.name, Scalar::None)) {
        Index::default_range(series.len())
    } else {
        Index::new(crate::series::infer_column(names), Scalar::None)
    };
    DataFrame::from_blocks(index, columns, data, blocks)
}

/// Returns the element at row `r` and column `c` of a C-ordered (rows, columns) buffer,
/// `None` past its end.
fn flat_at(data: &[f64], r: usize, columns: usize, c: usize) -> Option<&f64> {
    data.get(r.checked_mul(columns)?.checked_add(c)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The strides `blocks()` gives, unnormalized (the golden replay writes those of an
    /// axis of length 1 as 0). pandas 3.1.1:
    /// `pd.DataFrame({"x": [2, 1, 1]}).sort_values("x")._mgr.blocks[0].values.strides`
    /// is `(8, 8)` (numpy marks a one-column block Fortran order, so `take` keeps it),
    /// before the sort `(24, 8)`; with a float column `y` beside it both blocks have
    /// `(8, 8)`.
    #[test]
    fn sort_values_keeps_a_one_column_block_in_fortran_order() {
        let frame = Index::range(0, 3, 1, Scalar::None).and_then(|index| {
            DataFrame::new(
                index,
                Index::new(Column::Str(vec![Some("x".to_owned())]), Scalar::None),
                vec![Column::Int64(vec![2, 1, 1])],
            )
        });
        assert!(frame.is_ok(), "{frame:?}");
        let Ok(frame) = frame else { return };
        let strides: Vec<[isize; 2]> = frame.blocks().iter().map(|b| b.strides).collect();
        assert_eq!(strides, [[3, 1]]);
        let sorted = frame.sort_values(&Scalar::Str("x".to_owned()), true);
        assert!(sorted.is_ok(), "{sorted:?}");
        let Ok(sorted) = sorted else { return };
        let strides: Vec<[isize; 2]> = sorted.blocks().iter().map(|b| b.strides).collect();
        assert_eq!(strides, [[1, 1]]);
    }
}
