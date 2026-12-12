//! Missing values of a Series: `isna`, `notna`, `fillna`, `ffill`, `bfill`, `dropna`
//! and `interpolate` (`pandas/core/missing.py`, `generic.py`).

use eos_numeric::np;

use crate::column::Column;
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
    /// that is present; leading ones stay.
    #[must_use]
    pub fn ffill(&self) -> Self {
        let n = self.len();
        let mut positions: Vec<Option<usize>> = Vec::with_capacity(n);
        let mut last = None;
        for i in 0..n {
            if !self.values.is_na(i) {
                last = Some(i);
            }
            positions.push(if self.values.is_na(i) { last } else { Some(i) });
        }
        self.with_values(fill_from(&self.values, &positions))
    }

    /// Returns `Series.bfill()`: each missing value replaced by the next value that is
    /// present; trailing ones stay.
    #[must_use]
    pub fn bfill(&self) -> Self {
        let n = self.len();
        let mut positions: Vec<Option<usize>> = vec![None; n];
        let mut next = None;
        for i in (0..n).rev() {
            if !self.values.is_na(i) {
                next = Some(i);
            }
            positions[i] = if self.values.is_na(i) { next } else { Some(i) };
        }
        self.with_values(fill_from(&self.values, &positions))
    }

    /// Returns `Series.dropna()`: the values that are present, with their labels.
    #[must_use]
    pub fn dropna(&self) -> Self {
        let keep: Vec<usize> = (0..self.len()).filter(|&i| !self.values.is_na(i)).collect();
        self.take(&keep)
    }

    /// Returns `Series.interpolate(method)` with the defaults `limit_direction=
    /// "forward"` and no limit (`missing._interpolate_1d`).
    ///
    /// The missing values are `np.interp` of their x values over those of the values
    /// present (sorted by x), and then the missing values before the first value
    /// present are set to NaN again; the ones after the last take the last value. int64
    /// and bool hold no NaN and are copied.
    ///
    /// # Errors
    ///
    /// `ValueError("time-weighted interpolation only works on Series or DataFrames with
    /// a DatetimeIndex")`, `TypeError("Series cannot interpolate with object dtype.")`;
    /// [`Error::NotPorted`] for `str`.
    pub fn interpolate(&self, method: InterpolateMethod) -> Result<Self, Error> {
        if method == InterpolateMethod::Time
            && !matches!(self.index.column(), Column::Datetime64(..))
        {
            return Err(Error::Value(
                "time-weighted interpolation only works on Series or DataFrames with a DatetimeIndex"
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
            other => {
                return Err(Error::NotPorted(format!(
                    "interpolate of {}",
                    other.dtype().name()
                )));
            }
        };
        let invalid: Vec<bool> = values.iter().map(|x| x.is_nan()).collect();
        if invalid.iter().all(|&m| m) || invalid.iter().all(|&m| !m) {
            return Ok(self.clone());
        }
        #[allow(clippy::cast_precision_loss)]
        let x: Vec<f64> = match method {
            InterpolateMethod::Linear => (0..values.len()).map(|i| i as f64).collect(),
            InterpolateMethod::Time => match self.index.column() {
                Column::Datetime64(_, v) => v.iter().map(|&t| t as f64).collect(),
                _ => Vec::new(),
            },
        };
        let mut valid: Vec<usize> = (0..values.len()).filter(|&i| !invalid[i]).collect();
        // np.argsort of the valid x values; they are distinct where the port gets here.
        valid.sort_by(|&a, &b| x[a].partial_cmp(&x[b]).unwrap_or(std::cmp::Ordering::Equal));
        let xp: Vec<f64> = valid.iter().map(|&i| x[i]).collect();
        let fp: Vec<f64> = valid.iter().map(|&i| values[i]).collect();
        let missing: Vec<usize> = (0..values.len()).filter(|&i| invalid[i]).collect();
        let at: Vec<f64> = missing.iter().map(|&i| x[i]).collect();
        let filled = np::interp_array(&at, &xp, &fp)
            .map_err(|e| Error::NotPorted(format!("np.interp failed: {e}")))?;
        let mut result = values.clone();
        for (&i, &value) in missing.iter().zip(&filled) {
            result[i] = value;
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
    let resolved: Vec<usize> = (0..n).map(|i| positions[i].unwrap_or(i)).collect();
    values.take(&resolved)
}
