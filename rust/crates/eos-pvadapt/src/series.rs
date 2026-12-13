//! A time series as the reference holds one in a `pd.Series` with a tz-aware index.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::time::{MINUTE, Us, floor};

/// Values over time stamps: `pd.Series` with a `DatetimeIndex` in UTC.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Series {
    /// The time stamps.
    pub index: Vec<Us>,
    /// The values (NaN for a missing value).
    pub values: Vec<f64>,
}

impl Series {
    /// A series of time stamps and values of one length.
    ///
    /// # Errors
    ///
    /// A typed error for lengths that differ.
    pub fn new(index: Vec<Us>, values: Vec<f64>) -> Result<Self> {
        if index.len() != values.len() {
            return Err(Error::port(
                "series of index and values of different lengths",
            ));
        }
        Ok(Self { index, values })
    }

    /// A series of one value at every time stamp.
    #[must_use]
    pub fn constant(index: &[Us], value: f64) -> Self {
        Self {
            index: index.to_vec(),
            values: vec![value; index.len()],
        }
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the series is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// `series.reindex(index)`: the value at each time stamp, NaN where the series has
    /// none.
    ///
    /// # Errors
    ///
    /// `ValueError: cannot reindex on an axis with duplicate labels` for a series with a
    /// time stamp twice.
    pub fn reindex(&self, index: &[Us]) -> Result<Vec<f64>> {
        let lookup = self.lookup()?;
        Ok(index
            .iter()
            .map(|time| {
                lookup
                    .get(time)
                    .and_then(|&position| self.values.get(position).copied())
                    .unwrap_or(f64::NAN)
            })
            .collect())
    }

    /// The position of each time stamp.
    ///
    /// # Errors
    ///
    /// See [`Series::reindex`].
    pub fn lookup(&self) -> Result<HashMap<Us, usize>> {
        positions(&self.index)
    }
}

/// The position of each time stamp of an index without duplicates.
///
/// # Errors
///
/// `ValueError: cannot reindex on an axis with duplicate labels` for a time stamp twice.
pub fn positions(index: &[Us]) -> Result<HashMap<Us, usize>> {
    let mut lookup = HashMap::with_capacity(index.len());
    for (position, &time) in index.iter().enumerate() {
        if lookup.insert(time, position).is_some() {
            return Err(Error::value(
                "cannot reindex on an axis with duplicate labels",
            ));
        }
    }
    Ok(lookup)
}

/// Whether an index holds a time stamp twice (`index.has_duplicates`).
#[must_use]
pub fn has_duplicates(index: &[Us]) -> bool {
    let mut seen = std::collections::HashSet::with_capacity(index.len());
    index.iter().any(|time| !seen.insert(*time))
}

/// `pvakkuadaptmodel.py:_aware_index`: the time stamps must start on boundaries of
/// `resolution_minutes` in UTC.
///
/// # Errors
///
/// `ValueError: PV intervals must start on {n}-minute boundaries.`
pub fn aware_index(index: &[Us], resolution_minutes: i64) -> Result<()> {
    let step = resolution_minutes * MINUTE;
    if index.iter().any(|&time| floor(time, step) != time) {
        return Err(Error::value(format!(
            "PV intervals must start on {resolution_minutes}-minute boundaries."
        )));
    }
    Ok(())
}
