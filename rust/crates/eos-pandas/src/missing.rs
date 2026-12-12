//! Missing values of a Series: `isna`, `notna`, `fillna`, `ffill`, `bfill`, `dropna`
//! and `interpolate` (`pandas/core/missing.py`, `generic.py`).

use eos_numeric::{np, npsort};

use crate::column::{Column, NAT};
use crate::error::Error;
use crate::scalar::Scalar;
use crate::series::{Series, WhereOther};

/// How `Series.interpolate` places the values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterpolateMethod {
    /// `method="linear"`: by position (pandas uses `np.arange(len)` as the x values).
    Linear,
    /// `method="time"`: by the int64 counts of a `DatetimeIndex`.
    Time,
}

impl Series {
    /// Returns `Series.isna()`.
    #[must_use]
    pub fn isna(&self) -> Self {
        self.with_values(Column::Bool(self.values.na_mask()))
    }

    /// Returns `Series.notna()`.
    #[must_use]
    pub fn notna(&self) -> Self {
        self.with_values(Column::Bool(
            self.values.na_mask().iter().map(|m| !m).collect(),
        ))
    }

    /// Returns `Series.fillna(value)`: [`Series::where_`] of `notna` with the value, so
    /// the dtype follows the value (a bool into float64 makes object). Without a missing
    /// value the Series is copied as it is.
    ///
    /// # Errors
    ///
    /// See [`Series::where_`].
    pub fn fillna(&self, value: &Scalar) -> Result<Self, Error> {
        let present: Vec<bool> = self.values.na_mask().iter().map(|m| !m).collect();
        self.where_(&present, &WhereOther::Scalar(value.clone()))
    }

    /// Returns `Series.ffill()`: each missing value replaced by the last value before it
    /// that is present; leading ones take the first value, itself missing (an object
    /// `[None, NaN]` gives `[None, None]`).
    #[must_use]
    pub fn ffill(&self) -> Self {
        // int64 and bool hold no missing value: pandas returns a view of the values.
        if matches!(self.values, Column::Int64(_) | Column::Bool(_)) {
            return self.clone();
        }
        let n = self.len();
        let mut positions: Vec<Option<usize>> = Vec::with_capacity(n);
        // `pad_inplace` starts from the first value even if it is missing, so a leading
        // `None` of object runs over the NaN after it.
        let mut last = (n > 0).then_some(0);
        for i in 0..n {
            if !self.values.is_na(i) {
                last = Some(i);
            }
            positions.push(if self.values.is_na(i) { last } else { Some(i) });
        }
        self.with_values(fill_from(&self.values, &positions))
    }

    /// Returns `Series.bfill()`: each missing value replaced by the next value that is
    /// present; trailing ones take the last value, itself missing (an object
    /// `[None, NaN]` gives `[NaN, NaN]`).
    #[must_use]
    pub fn bfill(&self) -> Self {
        // int64 and bool hold no missing value: pandas returns a view of the values.
        if matches!(self.values, Column::Int64(_) | Column::Bool(_)) {
            return self.clone();
        }
        let n = self.len();
        let mut positions: Vec<Option<usize>> = Vec::with_capacity(n);
        // `backfill_inplace` starts from the last value even if it is missing.
        let mut next = n.checked_sub(1);
        for i in (0..n).rev() {
            if !self.values.is_na(i) {
                next = Some(i);
            }
            positions.push(next);
        }
        positions.reverse();
        self.with_values(fill_from(&self.values, &positions))
    }

    /// Returns `Series.dropna()`: the values that are present, with their labels.
    #[must_use]
    pub fn dropna(&self) -> Self {
        let present: Vec<bool> = (0..self.len()).map(|i| !self.values.is_na(i)).collect();
        self.masked(&present)
    }

    /// Returns `Series.interpolate(method)` with the defaults `limit_direction=
    /// "forward"` and no limit (`NDFrame.interpolate`, `Block.interpolate`,
    /// `missing._interpolate_1d`).
    ///
    /// The checks come in pandas' order: an empty Series is returned as it is; for
    /// `time` a missing label (NaT) in the index raises `NotImplementedError`; int64 and
    /// bool hold no NaN and are returned as they are (also for `time` on another index);
    /// object raises `TypeError("Series cannot interpolate with object dtype.")`, `str`
    /// `TypeError("Cannot interpolate with str dtype")`; `time` on an index that is not
    /// a `DatetimeIndex` raises `ValueError`.
    ///
    /// The missing values are `np.interp` of their x values over those of the values
    /// present, sorted by their int64 x values (`np.argsort` of the counts of a
    /// `DatetimeIndex`, before `np.interp` converts them to float64), and then the
    /// missing values before the first value present are set to NaN again; the ones after
    /// the last take the last value. Equal times among the values present stay in the
    /// order numpy's default argsort leaves them in ([`npsort::argsort_i64`]); at and
    /// after a run of them `np.interp` takes the last of the run.
    ///
    /// # Errors
    ///
    /// The exceptions above.
    pub fn interpolate(&self, method: InterpolateMethod) -> Result<Self, Error> {
        if self.is_empty() {
            return Ok(self.clone());
        }
        let times = match self.index.column() {
            Column::Datetime64(_, v) => Some(v),
            _ => None,
        };
        if method == InterpolateMethod::Time && times.as_ref().is_some_and(|v| v.contains(&NAT)) {
            return Err(Error::NotImplemented(
                "Interpolation with NaNs in the index has not been implemented. Try filling \
                 those NaNs before interpolating."
                    .to_owned(),
            ));
        }
        let values = match &self.values {
            Column::Float64(v) => v,
            Column::Int64(_) | Column::Bool(_) => return Ok(self.clone()),
            Column::Object(_) => {
                return Err(Error::Type(
                    "Series cannot interpolate with object dtype.".to_owned(),
                ));
            }
            Column::Str(_) => {
                return Err(Error::Type("Cannot interpolate with str dtype".to_owned()));
            }
            other => {
                return Err(Error::NotPorted(format!(
                    "interpolate of {}",
                    other.dtype().name()
                )));
            }
        };
        if method == InterpolateMethod::Time && times.is_none() {
            return Err(Error::Value(
                "time-weighted interpolation only works on Series or DataFrames with a DatetimeIndex"
                    .to_owned(),
            ));
        }
        let invalid: Vec<bool> = values.iter().map(|x| x.is_nan()).collect();
        if invalid.iter().all(|&m| m) || invalid.iter().all(|&m| !m) {
            // float64 is interpolated in a copy (`Block.interpolate`): a new array.
            return Ok(self.with_values(self.values.clone()));
        }
        // The x values as numpy holds them: positions, or the int64 counts of the times.
        let x: Vec<i64> = match (method, times) {
            (InterpolateMethod::Time, Some(v)) => v,
            _ => (0..values.len())
                .map(|i| i64::try_from(i).unwrap_or(i64::MAX))
                .collect(),
        };
        // (x, position) of the values present, in the order `np.argsort` (quicksort)
        // gives their x values: equal times keep the order numpy leaves them in.
        let present: Vec<(i64, usize)> = x
            .iter()
            .zip(&invalid)
            .enumerate()
            .filter_map(|(i, (&t, &m))| (!m).then_some((t, i)))
            .collect();
        let keys: Vec<i64> = present.iter().map(|&(t, _)| t).collect();
        let order = npsort::argsort_i64(&keys)
            .map_err(|e| Error::NotPorted(format!("np.argsort of the times: {e}")))?;
        let valid: Vec<(i64, usize)> = order
            .iter()
            .filter_map(|&k| present.get(k).copied())
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let as_float = |t: i64| t as f64;
        let xp: Vec<f64> = valid.iter().map(|&(t, _)| as_float(t)).collect();
        let fp: Vec<f64> = valid
            .iter()
            .filter_map(|&(_, i)| values.get(i).copied())
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let at: Vec<f64> = x
            .iter()
            .zip(&invalid)
            .filter_map(|(&t, &m)| m.then_some(t as f64))
            .collect();
        let filled = np::interp_array(&at, &xp, &fp)
            .map_err(|e| Error::NotPorted(format!("np.interp failed: {e}")))?;
        let mut result = values.clone();
        let missing = result
            .iter_mut()
            .zip(&invalid)
            .filter_map(|(r, &m)| m.then_some(r));
        for (slot, &value) in missing.zip(&filled) {
            *slot = value;
        }
        let first_valid = invalid.iter().position(|&m| !m).unwrap_or(0);
        for value in result.iter_mut().take(first_valid) {
            *value = f64::NAN;
        }
        Ok(self.with_values(Column::Float64(result)))
    }
}

/// Returns the values taken from `positions`, a position of `None` keeping its missing
/// value.
fn fill_from(values: &Column, positions: &[Option<usize>]) -> Column {
    let n = values.len();
    let resolved: Vec<usize> = (0..n)
        .map(|i| positions.get(i).copied().flatten().unwrap_or(i))
        .collect();
    values.take_in_range(&resolved)
}
