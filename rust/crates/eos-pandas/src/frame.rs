//! `pandas.DataFrame` of float64 and bool columns: columns, `pd.concat(axis=1)` and
//! the reductions along rows (`axis=1`) the reference uses.

use eos_numeric::{NdArray, np};

use crate::column::{Column, Dtype};
use crate::error::Error;
use crate::index::{Index, Labels, same_label};
use crate::scalar::Scalar;
use crate::series::{Series, concat_columns};

/// A DataFrame: an index, column labels and one column of values per label.
///
/// pandas keeps columns of one dtype in one two-dimensional block. A reduction along
/// the rows works on the transposed block, which is in Fortran order, so numpy adds the
/// columns of each row one after the other from `0.0` (`np::sum_axis0` of the columns as
/// rows) and not pairwise; a frame whose float64 columns were added one by one (several
/// blocks) is copied into one block by the transpose and gives the same order.
#[derive(Clone, Debug, PartialEq)]
pub struct DataFrame {
    /// The row labels.
    pub index: Index,
    /// The column labels.
    pub columns: Index,
    /// The columns, in the order of `columns`.
    pub data: Vec<Column>,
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

impl DataFrame {
    /// Returns a DataFrame of columns with one index.
    ///
    /// # Errors
    ///
    /// `ValueError` if a column has another length than the index or the labels another
    /// number than the columns.
    pub fn new(index: Index, columns: Index, data: Vec<Column>) -> Result<Self, Error> {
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
        Ok(Self {
            index,
            columns,
            data,
        })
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
                values: self.data[*c].clone(),
                index: self.index.clone(),
                name: self.columns.label(*c)?,
            }),
            _ => Err(Error::NotPorted(
                "a column label that occurs more than once".to_owned(),
            )),
        }
    }

    /// Returns `DataFrame.isna()`.
    #[must_use]
    pub fn isna(&self) -> Self {
        self.map_columns(|c| Column::Bool(c.na_mask()))
    }

    /// Returns `DataFrame.notna()`.
    #[must_use]
    pub fn notna(&self) -> Self {
        self.map_columns(|c| Column::Bool(c.na_mask().iter().map(|m| !m).collect()))
    }

    /// Returns the frame with every column replaced.
    fn map_columns(&self, f: impl Fn(&Column) -> Column) -> Self {
        Self {
            index: self.index.clone(),
            columns: self.columns.clone(),
            data: self.data.iter().map(f).collect(),
        }
    }

    /// Returns the float64 columns as the rows of an array (`columns x rows`), the
    /// memory of the transposed block.
    fn float_rows(&self) -> Result<NdArray<f64>, Error> {
        let mut flat = Vec::with_capacity(self.data.len() * self.index.len());
        for column in &self.data {
            match column {
                Column::Float64(v) => flat.extend_from_slice(v),
                other => {
                    return Err(Error::NotPorted(format!(
                        "reductions along rows of {} columns",
                        other.dtype().name()
                    )));
                }
            }
        }
        NdArray::from_vec(&[self.data.len(), self.index.len()], flat)
            .map_err(|e| Error::NotPorted(format!("array of the columns: {e}")))
    }

    /// Returns `DataFrame.sum(axis=1)`, `mean`, `max` or `min` of float64 columns
    /// (`nanops` with `axis=1` on the transposed block), a float64 Series with the index
    /// and no name.
    ///
    /// `sum`: NaN replaced by 0, the columns added from the first one; a row with fewer
    /// than `min_count` values present is NaN. `mean`: that sum over the count present,
    /// NaN for none. `max` and `min`: NaN replaced by `-inf` or `+inf`, the columns
    /// folded with `np.maximum` (`np::max_axis0`), NaN where no value is present.
    /// `skipna=False` keeps the NaN.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for frames with columns that are not float64, or no columns.
    pub fn reduce_rows(
        &self,
        how: RowReduction,
        skipna: bool,
        min_count: usize,
    ) -> Result<Series, Error> {
        let rows = self.float_rows()?;
        let ncols = self.data.len();
        let nrows = self.index.len();
        if ncols == 0 {
            return Err(Error::NotPorted(
                "reductions of a frame without columns".to_owned(),
            ));
        }
        let present: Vec<usize> = (0..nrows)
            .map(|r| self.data.iter().filter(|c| !c.is_na(r)).count())
            .collect();
        let fill = match how {
            RowReduction::Sum | RowReduction::Mean => 0.0,
            RowReduction::Max => f64::NEG_INFINITY,
            RowReduction::Min => f64::INFINITY,
        };
        let any_missing = rows.as_slice().iter().any(|x| x.is_nan());
        let filled: Vec<f64> = if skipna && any_missing {
            rows.as_slice()
                .iter()
                .map(|&x| if x.is_nan() { fill } else { x })
                .collect()
        } else {
            rows.as_slice().to_vec()
        };
        let filled = NdArray::from_vec(&[ncols, nrows], filled)
            .map_err(|e| Error::NotPorted(format!("array of the columns: {e}")))?;
        let values: Vec<f64> = match how {
            RowReduction::Sum => {
                let sums = np::sum_axis0(&filled);
                sums.iter()
                    .enumerate()
                    .map(|(r, &s)| {
                        let count = if skipna { present[r] } else { ncols };
                        if min_count > 0 && count < min_count {
                            f64::NAN
                        } else {
                            s
                        }
                    })
                    .collect()
            }
            RowReduction::Mean => {
                let sums = np::sum_axis0(&filled);
                #[allow(clippy::cast_precision_loss)]
                sums.iter()
                    .enumerate()
                    .map(|(r, &s)| {
                        let count = if skipna { present[r] } else { ncols } as f64;
                        if count == 0.0 { f64::NAN } else { s / count }
                    })
                    .collect()
            }
            RowReduction::Max | RowReduction::Min => {
                let extremes = if how == RowReduction::Max {
                    np::max_axis0(&filled)
                } else {
                    np::min_axis0(&filled)
                };
                extremes
                    .iter()
                    .enumerate()
                    .map(|(r, &m)| {
                        if skipna && present[r] == 0 {
                            f64::NAN
                        } else {
                            m
                        }
                    })
                    .collect()
            }
        };
        Ok(Series {
            values: Column::Float64(values),
            index: self.index.clone(),
            name: Scalar::None,
        })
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
            for (r, &b) in v.iter().enumerate() {
                values[r] = if all { values[r] && b } else { values[r] || b };
            }
        }
        Ok(Series {
            values: Column::Bool(values),
            index: self.index.clone(),
            name: Scalar::None,
        })
    }
}

/// Returns `pd.concat(series, axis=1, join=join)`: one column per Series, labelled by
/// its name, an unnamed Series by the count of the unnamed ones before it (`["x", 0]`,
/// dtype object), a `RangeIndex` if no Series has a name.
///
/// Equal indexes are kept. Otherwise `join="outer"` takes the union of the indexes in
/// the order they come (the labels of the first, then the new labels of the next ones,
/// not sorted: `concat` passes `sort=False`), `join="inner"` the labels of the first
/// that all others hold; each Series is reindexed to it (NaN where a label is missing,
/// int64 becoming float64).
///
/// # Errors
///
/// `ValueError("No objects to concatenate")`; [`Error::NotPorted`] for indexes that are
/// not unique or of different dtypes, and for `DatetimeIndex` that differ (their union
/// and intersection keep or infer the `freq`, which needs the offsets of part 2).
pub fn concat_axis1(series: &[Series], inner: bool) -> Result<DataFrame, Error> {
    let Some(first) = series.first() else {
        return Err(Error::Value("No objects to concatenate".to_owned()));
    };
    let mut index = first.index.clone();
    let all_equal = series.iter().all(|s| s.index.equals(&first.index));
    if !all_equal {
        for s in &series[1..] {
            if !s.index.is_unique() || !index.is_unique() || s.index.dtype() != index.dtype() {
                return Err(Error::NotPorted(
                    "concat of indexes that are not unique or differ in dtype".to_owned(),
                ));
            }
            if matches!(index.dtype(), Dtype::Datetime64(_)) {
                // `DatetimeIndex` unions and intersects sorted and keeps or infers the
                // `freq` (`DatetimeTimedeltaMixin._union`): offsets are not ported.
                return Err(Error::NotPorted(
                    "concat of DatetimeIndex that differ".to_owned(),
                ));
            }
            let a = index.column();
            let b = s.index.column();
            let joined = concat_columns(&a, &b)?;
            let keep: Vec<usize> = if inner {
                (0..a.len())
                    .filter(|&i| (0..b.len()).any(|j| same_label(&joined, i, &joined, a.len() + j)))
                    .collect()
            } else {
                let mut keep: Vec<usize> = (0..a.len()).collect();
                for j in 0..b.len() {
                    if !(0..a.len()).any(|i| same_label(&joined, i, &joined, a.len() + j)) {
                        keep.push(a.len() + j);
                    }
                }
                keep
            };
            let name = index.common_name(&s.index);
            index = Index::new(joined.take(&keep), name);
        }
    }
    let mut data = Vec::with_capacity(series.len());
    for s in series {
        data.push(s.reindex(&index, false, None, None)?.values);
    }
    // `_Concatenator._get_concat_axis`: an unnamed Series is named by the count of the
    // unnamed ones before it.
    let mut unnamed = 0_i64;
    let names: Vec<Scalar> = series
        .iter()
        .map(|s| match &s.name {
            Scalar::None => {
                unnamed += 1;
                Scalar::Int(unnamed - 1)
            }
            name => name.clone(),
        })
        .collect();
    let columns = if series.iter().all(|s| matches!(s.name, Scalar::None)) {
        Index::range(
            0,
            i64::try_from(series.len()).unwrap_or(i64::MAX),
            1,
            Scalar::None,
        )
    } else {
        Index::new(crate::series::infer_column(names), Scalar::None)
    };
    if let Labels::Values(_) = &index.labels {
        index.freq = None;
    }
    DataFrame::new(index, columns, data)
}
