//! Time series of plain vectors in place of the pandas objects of the reference.
//!
//! A [`Series`] is a pandas `Series` of float64 over a `DatetimeIndex` in UTC, a
//! [`Frame`] a `DataFrame` of float64 columns of known names over such an index. The
//! indexes the model builds are increasing and hold every instant once (SMARD and
//! Open-Meteo answers are sorted and deduplicated where they are read); the lookups
//! here rely on it: [`position`] searches by bisection.

use crate::cal::Ns;

/// A float64 series over instants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Series {
    /// The instants, increasing.
    pub index: Vec<Ns>,
    /// One value per instant; NaN is a missing value.
    pub values: Vec<f64>,
}

impl Series {
    /// A series of instants and values of the same length.
    #[must_use]
    pub fn new(index: Vec<Ns>, values: Vec<f64>) -> Self {
        Self { index, values }
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether there are no values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `series.reindex(index)`: the value at each instant, NaN where there is none.
    #[must_use]
    pub fn reindex(&self, index: &[Ns]) -> Vec<f64> {
        reindex(&self.index, &self.values, index)
    }

    /// `series.dropna()`.
    #[must_use]
    pub fn dropna(&self) -> Self {
        let (index, values) = self
            .index
            .iter()
            .zip(&self.values)
            .filter(|(_, v)| !v.is_nan())
            .map(|(&t, &v)| (t, v))
            .unzip();
        Self { index, values }
    }

    /// The rows where `keep` holds.
    #[must_use]
    pub fn filter(&self, keep: &[bool]) -> Self {
        let (index, values) = self
            .index
            .iter()
            .zip(&self.values)
            .zip(keep)
            .filter(|(_, k)| **k)
            .map(|((&t, &v), _)| (t, v))
            .unzip();
        Self { index, values }
    }
}

/// A frame of float64 columns over instants; the names of the columns are those of the
/// caller's constants, in their order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// The instants, increasing.
    pub index: Vec<Ns>,
    /// The columns, each one value per instant.
    pub columns: Vec<Vec<f64>>,
}

impl Frame {
    /// A frame of an index and its columns.
    #[must_use]
    pub fn new(index: Vec<Ns>, columns: Vec<Vec<f64>>) -> Self {
        Self { index, columns }
    }

    /// A frame of `width` columns without rows.
    #[must_use]
    pub fn empty(width: usize) -> Self {
        Self {
            index: Vec::new(),
            columns: vec![Vec::new(); width],
        }
    }

    /// The number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Column `c` as a series.
    #[must_use]
    pub fn column(&self, c: usize) -> Series {
        Series::new(
            self.index.clone(),
            self.columns.get(c).cloned().unwrap_or_default(),
        )
    }

    /// The rows where `keep` holds (`frame[mask]`).
    #[must_use]
    pub fn filter(&self, keep: &[bool]) -> Self {
        let rows: Vec<usize> = keep
            .iter()
            .enumerate()
            .filter(|(_, k)| **k)
            .map(|(i, _)| i)
            .collect();
        self.take(&rows)
    }

    /// The rows at the positions `rows`.
    #[must_use]
    pub fn take(&self, rows: &[usize]) -> Self {
        Self {
            index: rows
                .iter()
                .filter_map(|&i| self.index.get(i).copied())
                .collect(),
            columns: self
                .columns
                .iter()
                .map(|column| {
                    rows.iter()
                        .map(|&i| column.get(i).copied().unwrap_or(f64::NAN))
                        .collect()
                })
                .collect(),
        }
    }

    /// `frame.reindex(index)`: the rows at the instants, NaN rows where there is none.
    #[must_use]
    pub fn reindex(&self, index: &[Ns]) -> Self {
        let positions: Vec<Option<usize>> =
            index.iter().map(|&t| position(&self.index, t)).collect();
        Self {
            index: index.to_vec(),
            columns: self
                .columns
                .iter()
                .map(|column| {
                    positions
                        .iter()
                        .map(|p| p.and_then(|i| column.get(i).copied()).unwrap_or(f64::NAN))
                        .collect()
                })
                .collect(),
        }
    }

    /// `frame.isna().all(axis=1)`: whether every column of a row is NaN.
    #[must_use]
    pub fn all_na(&self) -> Vec<bool> {
        (0..self.len())
            .map(|i| {
                self.columns
                    .iter()
                    .all(|c| c.get(i).is_none_or(|v| v.is_nan()))
            })
            .collect()
    }

    /// `frame.notna().all(axis=1)`: whether no column of a row is NaN.
    #[must_use]
    pub fn all_present(&self) -> Vec<bool> {
        (0..self.len())
            .map(|i| {
                self.columns
                    .iter()
                    .all(|c| c.get(i).is_some_and(|v| !v.is_nan()))
            })
            .collect()
    }
}

/// The position of an instant in an increasing index of unique instants.
#[must_use]
pub fn position(index: &[Ns], t: Ns) -> Option<usize> {
    index.binary_search(&t).ok()
}

/// The values at the instants `target` of a series `(index, values)`, NaN where the
/// series has none.
#[must_use]
pub fn reindex(index: &[Ns], values: &[f64], target: &[Ns]) -> Vec<f64> {
    target
        .iter()
        .map(|&t| {
            position(index, t)
                .and_then(|i| values.get(i).copied())
                .unwrap_or(f64::NAN)
        })
        .collect()
}

/// `a.intersection(b)` of two increasing indexes: the instants of both, increasing.
#[must_use]
pub fn intersection(a: &[Ns], b: &[Ns]) -> Vec<Ns> {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while let (Some(&x), Some(&y)) = (a.get(i), b.get(j)) {
        match x.cmp(&y) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(x);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// Whether an index increases strictly (sorted, every instant once).
#[must_use]
pub fn is_strictly_increasing(index: &[Ns]) -> bool {
    index.windows(2).all(|w| matches!(w, [a, b] if a < b))
}
