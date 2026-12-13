//! The numpy and pandas reductions the adaptive PV correction uses, over plain slices.
//!
//! The bar of 2026-12-13 asks for results within 1e-9 relative, not for the bits of
//! numpy's summation order or of LAPACK: sums are plain left-to-right sums, the linear
//! systems are solved by Gaussian elimination with partial pivoting (what LAPACK's
//! `dgesv` computes, in another order of the operations).

use eos_numeric::np;

use crate::error::{Error, Result};

/// `np.clip(x, lo, hi)`: `minimum(maximum(x, lo), hi)`, which keeps a NaN.
#[must_use]
pub fn clip(x: f64, lo: f64, hi: f64) -> f64 {
    np::minimum(np::maximum(x, lo), hi)
}

/// `Series.clip(lower=lo)`: a NaN stays.
#[must_use]
pub fn clip_lower(x: f64, lo: f64) -> f64 {
    np::maximum(x, lo)
}

/// `Series.clip(lower=0, upper=capacity if capacity > 0 else None)`.
#[must_use]
pub fn clip_capacity(x: f64, capacity: f64) -> f64 {
    let lower = clip_lower(x, 0.0);
    if capacity > 0.0 && !lower.is_nan() {
        np::minimum(lower, capacity)
    } else {
        lower
    }
}

/// `Series.clip(lower=0, upper=paco)` with an optional upper bound (`None`: no bound).
#[must_use]
pub fn clip_paco(x: f64, paco: Option<f64>) -> f64 {
    let lower = clip_lower(x, 0.0);
    match paco {
        Some(upper) if !lower.is_nan() && !upper.is_nan() => np::minimum(lower, upper),
        _ => lower,
    }
}

/// `Series.clip(upper=paco)` with an optional bound.
#[must_use]
pub fn clip_upper_opt(x: f64, paco: Option<f64>) -> f64 {
    match paco {
        Some(upper) if !x.is_nan() && !upper.is_nan() => np::minimum(x, upper),
        _ => x,
    }
}

/// `np.nansum`.
#[must_use]
pub fn nansum(values: impl IntoIterator<Item = f64>) -> f64 {
    values.into_iter().filter(|value| !value.is_nan()).sum()
}

/// `np.sum` (a NaN propagates).
#[must_use]
pub fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    values.into_iter().sum()
}

/// `np.mean` of a non-empty slice; NaN for an empty one.
#[must_use]
pub fn mean(values: &[f64]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum(values.iter().copied()) / count
}

/// `np.std(values, ddof=ddof)` and `Series.std(ddof=ddof)`: NaN where fewer values than
/// `ddof + 1` remain.
#[must_use]
pub fn std(values: &[f64], ddof: usize) -> f64 {
    if values.len() <= ddof {
        return f64::NAN;
    }
    let center = mean(values);
    #[allow(clippy::cast_precision_loss)]
    let divisor = (values.len() - ddof) as f64;
    (sum(values
        .iter()
        .map(|value| (value - center) * (value - center)))
        / divisor)
        .sqrt()
}

/// `np.dot` of two slices of one length.
#[must_use]
pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `np.interp(x, xp, fp)` for increasing `xp` of at least two points.
#[must_use]
pub fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let (Some(&first), Some(&last)) = (xp.first(), xp.last()) else {
        return f64::NAN;
    };
    if x.is_nan() {
        return x;
    }
    if x <= first {
        return fp.first().copied().unwrap_or(f64::NAN);
    }
    if x >= last {
        return fp.last().copied().unwrap_or(f64::NAN);
    }
    // The last j with xp[j] <= x.
    let j = xp.partition_point(|&point| point <= x).saturating_sub(1);
    let (Some(&x0), Some(&x1), Some(&y0), Some(&y1)) =
        (xp.get(j), xp.get(j + 1), fp.get(j), fp.get(j + 1))
    else {
        return f64::NAN;
    };
    let slope = (y1 - y0) / (x1 - x0);
    let mut value = slope * (x - x0) + y0;
    if value.is_nan() {
        value = slope * (x - x1) + y1;
        if value.is_nan() && y0 == y1 {
            value = y0;
        }
    }
    value
}

/// `Series.quantile(q)` with the default linear interpolation, of the values (NaN
/// skipped); NaN for no values.
#[must_use]
pub fn quantile(values: &[f64], q: f64) -> f64 {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| !v.is_nan()).collect();
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted.sort_by(f64::total_cmp);
    #[allow(clippy::cast_precision_loss)]
    let n = sorted.len() as f64;
    // numpy's `_compute_virtual_index` for alpha = beta = 1.
    let virtual_index = (n - 1.0) * q;
    let below = virtual_index.floor();
    let gamma = virtual_index - below;
    let last = sorted.len() - 1;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let index = |position: f64| -> usize {
        if position <= 0.0 {
            0
        } else {
            (position as usize).min(last)
        }
    };
    let a = sorted[index(below)];
    let b = sorted[index(below + 1.0)];
    // numpy's `_lerp`.
    let difference = b - a;
    if gamma >= 0.5 {
        b - difference * (1.0 - gamma)
    } else {
        a + difference * gamma
    }
}

/// A dense square matrix in row order.
#[derive(Debug, Clone, PartialEq)]
pub struct Matrix {
    /// The number of rows and columns.
    pub n: usize,
    /// The entries, row after row.
    pub data: Vec<f64>,
}

impl Matrix {
    /// A matrix of zeros.
    #[must_use]
    pub fn zeros(n: usize) -> Self {
        Self {
            n,
            data: vec![0.0; n * n],
        }
    }

    /// Adds to the entry at a row and a column.
    pub fn add(&mut self, row: usize, column: usize, value: f64) {
        if let Some(entry) = self.data.get_mut(row * self.n + column) {
            *entry += value;
        }
    }
}

/// `np.linalg.solve(matrix, rhs)`: Gaussian elimination with partial pivoting.
///
/// # Errors
///
/// `LinAlgError: Singular matrix` for an exactly zero pivot, as LAPACK reports it; a
/// typed error for a right-hand side of another length.
pub fn solve(matrix: &Matrix, rhs: &[f64]) -> Result<Vec<f64>> {
    let n = matrix.n;
    if rhs.len() != n || matrix.data.len() != n * n {
        return Err(Error::port("linear system of inconsistent shape"));
    }
    let mut a = matrix.data.clone();
    let mut b = rhs.to_vec();
    for column in 0..n {
        let mut pivot = column;
        let mut largest = a[column * n + column].abs();
        for row in column + 1..n {
            let value = a[row * n + column].abs();
            if value > largest {
                largest = value;
                pivot = row;
            }
        }
        if a[pivot * n + column] == 0.0 {
            return Err(Error::singular());
        }
        if pivot != column {
            for k in 0..n {
                a.swap(column * n + k, pivot * n + k);
            }
            b.swap(column, pivot);
        }
        let diagonal = a[column * n + column];
        for row in column + 1..n {
            let factor = a[row * n + column] / diagonal;
            if factor != 0.0 {
                for k in column..n {
                    a[row * n + k] -= factor * a[column * n + k];
                }
                b[row] -= factor * b[column];
            }
        }
    }
    let mut x = vec![0.0; n];
    for row in (0..n).rev() {
        let mut value = b[row];
        for k in row + 1..n {
            value -= a[row * n + k] * x[k];
        }
        x[row] = value / a[row * n + row];
    }
    Ok(x)
}

/// `np.exp2`.
#[must_use]
pub fn exp2(x: f64) -> f64 {
    x.exp2()
}
