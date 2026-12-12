//! numpy functions as numpy 2.4 computes them for float64.
//!
//! Every function is replayed against golden cases in `tests/golden_np.rs`.

use crate::NdArray;

/// Returns `np.interp(x, xp, fp)` for one value: the piecewise linear function through the
/// points `(xp, fp)` at `x`, constant outside the points.
///
/// `xp` must be increasing and without NaN, as numpy requires (it does not check either).
/// Where a point is repeated, the value of the last of them counts at the point itself.
///
/// # Panics
///
/// If `xp` is empty or `fp` has another length, where numpy raises `ValueError`.
#[must_use]
pub fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    assert!(!xp.is_empty(), "array of sample points is empty");
    assert!(xp.len() == fp.len(), "fp and xp are not of the same length");
    let last = xp.len() - 1;
    if last == 0 {
        // One point: its value is left of it, right of it and on it, also for a NaN.
        return fp[0];
    }
    if x.is_nan() {
        return x;
    }
    if x > xp[last] {
        return fp[last];
    }
    if x < xp[0] {
        return fp[0];
    }
    // The last point that is not right of x.
    let j = xp.partition_point(|&point| point <= x) - 1;
    if j == last || xp[j] == x {
        return fp[j];
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    let mut value = slope * (x - xp[j]) + fp[j];
    if value.is_nan() {
        // numpy tries from the other point, e.g. for an infinite value at one end.
        value = slope * (x - xp[j + 1]) + fp[j + 1];
        if value.is_nan() && fp[j] == fp[j + 1] {
            value = fp[j];
        }
    }
    value
}

/// The length up to which numpy adds a block with eight running sums.
const PAIRWISE_BLOCK: usize = 128;

/// Returns the sum of a block as numpy's `pairwise_sum` computes it.
fn pairwise_sum(values: &[f64]) -> f64 {
    let n = values.len();
    if n < 8 {
        let mut sum = -0.0;
        for &value in values {
            sum += value;
        }
        return sum;
    }
    if n <= PAIRWISE_BLOCK {
        let mut sums = [0.0; 8];
        sums.copy_from_slice(&values[..8]);
        let (chunks, rest) = values[8..].as_chunks::<8>();
        for chunk in chunks {
            for (sum, &value) in sums.iter_mut().zip(chunk) {
                *sum += value;
            }
        }
        let mut sum = ((sums[0] + sums[1]) + (sums[2] + sums[3]))
            + ((sums[4] + sums[5]) + (sums[6] + sums[7]));
        for &value in rest {
            sum += value;
        }
        return sum;
    }
    let mut half = n / 2;
    half -= half % 8;
    pairwise_sum(&values[..half]) + pairwise_sum(&values[half..])
}

/// Returns `np.sum(values)` of a one-dimensional array.
///
/// numpy does not add from left to right: up to 128 values it keeps eight running sums,
/// above it splits the array in halves. A plain loop gives other bits from 8 values on.
/// The same holds for `values.sum()` and for a sum along the last axis, see [`sum_axis1`].
#[must_use]
pub fn sum(values: &[f64]) -> f64 {
    0.0 + pairwise_sum(values)
}

/// Returns `np.mean(values)` of a one-dimensional array: [`sum`] divided by the length.
///
/// An empty array gives NaN, like numpy (which also warns).
#[must_use]
pub fn mean(values: &[f64]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    sum(values) / count
}

/// Returns `(rows, columns)` of a two-dimensional array.
fn rows_and_columns(values: &NdArray<f64>) -> (usize, usize) {
    match *values.shape() {
        [rows, columns] => (rows, columns),
        ref shape => panic!("expected two dimensions, found shape {shape:?}"),
    }
}

/// Returns `values.sum(axis=0)` of a two-dimensional numpy array in C order: one sum per
/// column.
///
/// numpy adds the rows from the first one down, each column from left to right in time, so
/// this is a plain loop and not the pairwise sum of [`sum`]. The exception is an array of
/// one column, which numpy sums like a one-dimensional array.
///
/// The result belongs to the memory layout: for an array in Fortran order (e.g. a
/// transposed one) numpy gives other bits. Check the layout of the array in the Python
/// code.
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis0(values: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    if columns == 1 {
        return vec![sum(values.as_slice())];
    }
    let mut sums = vec![0.0; columns];
    for row in 0..rows {
        for (column, sum) in sums.iter_mut().enumerate() {
            *sum += values[[row, column]];
        }
    }
    sums
}

/// Returns `values.sum(axis=1)` (also `axis=-1`) of a two-dimensional numpy array in C
/// order: one sum per row, each computed like [`sum`].
///
/// # Panics
///
/// If the array does not have two dimensions.
#[must_use]
pub fn sum_axis1(values: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = rows_and_columns(values);
    if columns == 0 {
        return vec![0.0; rows];
    }
    values.as_slice().chunks_exact(columns).map(sum).collect()
}

/// Returns `np.linspace(start, stop, num)`: `num` values from `start` to `stop` inclusive.
///
/// numpy computes `index * step + start` with `step = (stop - start) / (num - 1)` and then
/// sets the last value to `stop` itself.
#[must_use]
pub fn linspace(start: f64, stop: f64, num: usize) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss)]
    let mut values: Vec<f64> = (0..num).map(|index| index as f64).collect();
    let delta = stop - start;
    if num > 1 {
        #[allow(clippy::cast_precision_loss)]
        let divisions = (num - 1) as f64;
        let step = delta / divisions;
        for value in &mut values {
            // numpy avoids a step of 0 from an underflow by dividing first.
            *value = if step == 0.0 {
                *value / divisions * delta
            } else {
                *value * step
            };
        }
    } else {
        for value in &mut values {
            *value *= delta;
        }
    }
    for value in &mut values {
        *value += start;
    }
    if num > 1 {
        values[num - 1] = stop;
    }
    values
}

/// Returns `np.clip(x, low, high)` with scalar bounds: `x` limited to `low..=high`.
///
/// A NaN stays NaN, a NaN bound gives NaN, a zero keeps its sign against a bound that is
/// the other zero, and with `low > high` the result is `high`.
#[must_use]
pub fn clip(x: f64, low: f64, high: f64) -> f64 {
    if low.is_nan() || high.is_nan() {
        return f64::NAN;
    }
    let raised = if x < low { low } else { x };
    if raised > high { high } else { raised }
}

/// Returns `np.maximum(a, b)` of two floats: NaN if either is NaN, else `a` if it is
/// greater, else `b`.
///
/// Of two zeros of different sign this is `b`, the opposite of Python's `max(a, b)`
/// ([`crate::py::max`]). numpy leaves that case to the processor: it holds for x86-64, see
/// `rust/PORTING.md`.
#[must_use]
pub fn maximum(a: f64, b: f64) -> f64 {
    if a.is_nan() || a > b { a } else { b }
}

/// Returns `np.minimum(a, b)` of two floats: NaN if either is NaN, else `a` if it is
/// less, else `b`.
///
/// Of two zeros of different sign this is `b`, see [`maximum`].
#[must_use]
pub fn minimum(a: f64, b: f64) -> f64 {
    if a.is_nan() || a < b { a } else { b }
}

/// Returns `values.max()` or `np.max(values)` of a one-dimensional array: NaN if a value
/// is NaN, else the largest value (of zeros of different sign the last one).
///
/// In compiled code it is [`crate::njit::max`]. `None` for no values, where numpy raises
/// `ValueError`.
#[must_use]
pub fn max(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(maximum)
}

/// Returns `values.min()` or `np.min(values)` of a one-dimensional array: NaN if a value
/// is NaN, else the smallest value (of zeros of different sign the last one).
///
/// In compiled code it is [`crate::njit::min`]. `None` for no values, where numpy raises
/// `ValueError`.
#[must_use]
pub fn min(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(minimum)
}

/// Returns `np.argsort(values, kind="stable")`: the indices that sort the values, equal
/// values in their order.
///
/// Zeros of both signs are equal and NaN comes last. `kind="mergesort"` and the argsort of
/// compiled code with one of these kinds give the same order. An argsort without `kind` is
/// not stable: its order of equal values belongs to numpy's implementation.
#[must_use]
pub fn argsort_stable(values: &[f64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    // `sort_by` is stable. NaN compares greater than every number and equal to NaN.
    order.sort_by(|&left, &right| {
        let (left, right) = (values[left], values[right]);
        left.partial_cmp(&right)
            .unwrap_or_else(|| left.is_nan().cmp(&right.is_nan()))
    });
    order
}
