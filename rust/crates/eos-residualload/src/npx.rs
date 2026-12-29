//! The numpy and pandas reductions the model calls, over plain slices.
//!
//! Each function names the call of the reference and the library code it follows
//! (numpy 2.4.6, pandas 3.1.2). Only the arguments EOS passes are covered.

use eos_numeric::np;

/// The length as numpy's `npy_intp`.
fn signed(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// The values as `ndarray.partition(kth)` leaves them (numpy's introselect,
/// [`np::partition`]); unchanged where the partition refuses the kth (no values).
fn partitioned(values: &[f64], kth: &[isize]) -> Vec<f64> {
    let mut values = values.to_vec();
    // An error leaves the values as they were; the callers find no element then.
    let _ = np::partition(&mut values, kth);
    values
}

/// The neighbours of a virtual index (`_get_indexes`) and the weight (`_get_gamma`).
fn neighbours(virtual_index: f64, n: usize) -> (isize, isize, f64) {
    #[allow(clippy::cast_precision_loss)]
    let last = n as f64 - 1.0;
    let (previous, next) = if virtual_index.is_nan() || virtual_index >= last {
        (-1, -1)
    } else if virtual_index < 0.0 {
        (0, 0)
    } else {
        #[allow(clippy::cast_possible_truncation)]
        let p = virtual_index.floor() as isize;
        (p, p.saturating_add(1))
    };
    #[allow(clippy::cast_precision_loss)]
    let gamma = virtual_index - previous as f64;
    (previous, next, gamma)
}

/// The element of a neighbour: a negative position counts from the end.
fn at(part: &[f64], raw: isize) -> f64 {
    let position = usize::try_from(raw).unwrap_or_else(|_| part.len().wrapping_sub(1));
    part.get(position).copied().unwrap_or(f64::NAN)
}

/// numpy's `_lerp(a, b, t)`.
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    let diff = b - a;
    if t >= 0.5 {
        b - diff * (1.0 - t)
    } else {
        a + diff * t
    }
}

/// `np.quantile(values, q)` with the method `linear`: NaN for no values or a NaN among
/// them (numpy raises for no values; the callers never pass none).
///
/// Also `Series.quantile(q)` of values without NaN (`array_algos/quantile.py`), which is
/// `np.quantile` of them.
#[must_use]
pub fn quantile(values: &[f64], q: f64) -> f64 {
    quantiles(values, &[q]).first().copied().unwrap_or(f64::NAN)
}

/// `np.quantile(values, qs)` of one dimension: one value per quantile.
#[must_use]
pub fn quantiles(values: &[f64], qs: &[f64]) -> Vec<f64> {
    let n = values.len();
    if n == 0 {
        return vec![f64::NAN; qs.len()];
    }
    #[allow(clippy::cast_precision_loss)]
    let count = n as f64 - 1.0;
    let found: Vec<(isize, isize, f64)> = qs.iter().map(|&q| neighbours(count * q, n)).collect();
    let mut kth: Vec<isize> = vec![0, -1];
    for &(p, x, _) in &found {
        kth.push(p);
        kth.push(x);
    }
    // `np.unique` before numpy makes the negative kth positive.
    kth.sort_unstable();
    kth.dedup();
    let part = partitioned(values, &kth);
    let nan = at(&part, -1).is_nan();
    found
        .iter()
        .map(|&(p, x, gamma)| {
            if nan {
                f64::NAN
            } else {
                lerp(at(&part, p), at(&part, x), gamma)
            }
        })
        .collect()
}

/// `np.median(values)`: the middle value, or the mean of the two middle values, of the
/// values partitioned at the middle and at the last position; NaN with a NaN among them
/// or for no values.
#[must_use]
pub fn median(values: &[f64]) -> f64 {
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    let middle = n / 2;
    let half = signed(middle);
    let (kth, low) = if n % 2 == 1 {
        (vec![half, -1], middle)
    } else {
        (
            vec![half.saturating_sub(1), half, -1],
            middle.saturating_sub(1),
        )
    };
    let part = partitioned(values, &kth);
    if at(&part, -1).is_nan() {
        return f64::NAN;
    }
    part.get(low..=middle).map_or(f64::NAN, np::mean)
}

/// `np.mean(values)` (also `Series.mean()` of values without NaN, `nanops.nanmean`):
/// numpy's pairwise sum over the count; NaN for no values.
#[must_use]
pub fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    np::mean(values)
}

/// `np.var(values)` (`ddof=0`, `_methods._var`): the pairwise sum of the squared
/// distances from the mean, over the count.
#[must_use]
pub fn var(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f64;
    let mean = np::sum(values) / count;
    let squares: Vec<f64> = values
        .iter()
        .map(|&x| {
            let d = x - mean;
            d * d
        })
        .collect();
    np::sum(&squares) / count
}

/// `np.cov(x, y, ddof=0)[0, 1]`: the mean of the products of the distances from the
/// means, the product sum times `1 / n`.
///
/// The reference multiplies the centred rows with `np.dot`, which OpenBLAS computes with
/// the fused multiply-adds of its kernels in an order of its own; this pairwise sum
/// agrees with it to about 1e-15 relative, not in every bit.
#[must_use]
pub fn cov(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    if n == 0 {
        return f64::NAN;
    }
    #[allow(clippy::cast_precision_loss)]
    let count = n as f64;
    let (mx, my) = (np::sum(&x[..n]) / count, np::sum(&y[..n]) / count);
    let products: Vec<f64> = x
        .iter()
        .zip(y)
        .map(|(&a, &b)| (a - mx) * (b - my))
        .collect();
    np::sum(&products) * (1.0 / count)
}

/// Python's `max(a, b)`: `b` only if it is greater, so a NaN `a` stays.
#[must_use]
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `min(a, b)`: `b` only if it is less, so a NaN `a` stays.
#[must_use]
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `series.rolling(window, min_periods=min_periods).quantile(q)` with `0 < q < 1`
/// (`pandas/_libs/window/aggregations.pyx:roll_quantile`, interpolation `linear`).
///
/// Window `i` holds the values `i + 1 - window ..= i` that are not NaN (infinities count
/// as NaN, `_prep_values`), kept sorted; a value enters after the values equal to it and
/// leaves as the first of them. With fewer than `min_periods` values the result is NaN,
/// with one that value, else at `idx = q * (nobs - 1)` the value there if `idx` is whole,
/// else `vlow + (vhigh - vlow) * (idx - floor(idx))`.
#[must_use]
pub fn rolling_quantile(values: &[f64], window: usize, min_periods: usize, q: f64) -> Vec<f64> {
    let values: Vec<f64> = values
        .iter()
        .map(|&x| if x.is_infinite() { f64::NAN } else { x })
        .collect();
    let minp = min_periods.max(1);
    let mut sorted: Vec<f64> = Vec::new();
    let mut output = Vec::with_capacity(values.len());
    for (i, &val) in values.iter().enumerate() {
        if !val.is_nan() {
            let at = sorted.partition_point(|&v| v <= val);
            sorted.insert(at, val);
        }
        if i >= window
            && let Some(&old) = values.get(i - window)
            && !old.is_nan()
        {
            let at = sorted.partition_point(|&v| v < old);
            if sorted.get(at) == Some(&old) {
                sorted.remove(at);
            }
        }
        output.push(if sorted.len() >= minp {
            window_quantile(&sorted, q)
        } else {
            f64::NAN
        });
    }
    output
}

/// The quantile `q` of the sorted values of a window as `roll_quantile` interpolates it.
fn window_quantile(sorted: &[f64], q: f64) -> f64 {
    let nobs = sorted.len();
    if nobs == 1 {
        return sorted.first().copied().unwrap_or(f64::NAN);
    }
    #[allow(clippy::cast_precision_loss)]
    let idx_with_fraction = q * (nobs - 1) as f64;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = idx_with_fraction as usize;
    #[allow(clippy::cast_precision_loss)]
    if idx_with_fraction == idx as f64 {
        sorted.get(idx).copied().unwrap_or(f64::NAN)
    } else {
        match (sorted.get(idx), sorted.get(idx.saturating_add(1))) {
            (Some(&vlow), Some(&vhigh)) => vlow + (vhigh - vlow) * (idx_with_fraction - idx as f64),
            _ => f64::NAN,
        }
    }
}

/// `series.groupby(keys).mean()` and `.count()` of float64 values whose group codes
/// increase (`codes[i]` is the group of value `i`, groups `0..groups`).
///
/// pandas 3.1.2 adds the groups with `np.add.reduceat` when no value is NaN
/// (`_reduceat_aggregate`), else with the Kahan sums of `group_mean`, NaN skipped. The
/// mean is the sum over the count, NaN for a group without values; the count counts the
/// values that are not NaN.
#[must_use]
pub fn group_mean_sorted(values: &[f64], codes: &[usize], groups: usize) -> (Vec<f64>, Vec<i64>) {
    let mut counts = vec![0_i64; groups];
    for (&v, &g) in values.iter().zip(codes) {
        if !v.is_nan()
            && let Some(c) = counts.get_mut(g)
        {
            *c = c.saturating_add(1);
        }
    }
    let nan = values.iter().any(|v| v.is_nan());
    let sums = if nan || values.is_empty() {
        None
    } else {
        reduceat_sums(values, codes, groups)
    };
    let sums = sums.unwrap_or_else(|| kahan_sums(values, codes, groups));
    #[allow(clippy::cast_precision_loss)]
    let means = sums
        .iter()
        .zip(&counts)
        .map(|(&s, &c)| if c == 0 { f64::NAN } else { s / c as f64 })
        .collect();
    (means, counts)
}

/// The sums of the runs of equal codes with `np.add.reduceat`.
fn reduceat_sums(values: &[f64], codes: &[usize], groups: usize) -> Option<Vec<f64>> {
    let starts: Vec<usize> = (0..codes.len())
        .filter(|&i| i == 0 || codes.get(i) != i.checked_sub(1).and_then(|j| codes.get(j)))
        .collect();
    let indices: Vec<isize> = starts.iter().map(|&i| signed(i)).collect();
    let segment_sums = np::add_reduceat(values, &indices).ok()?;
    let mut sums = vec![0.0; groups];
    for (&start, sum) in starts.iter().zip(segment_sums) {
        if let Some(slot) = codes.get(start).and_then(|&g| sums.get_mut(g)) {
            *slot = sum;
        }
    }
    Some(sums)
}

/// The Kahan sums of `group_mean`: the compensation is reset when it is NaN.
fn kahan_sums(values: &[f64], codes: &[usize], groups: usize) -> Vec<f64> {
    let mut sums = vec![0.0_f64; groups];
    let mut compensation = vec![0.0_f64; groups];
    for (&val, &g) in values.iter().zip(codes) {
        if val.is_nan() {
            continue;
        }
        let (Some(sum), Some(comp)) = (sums.get_mut(g), compensation.get_mut(g)) else {
            continue;
        };
        let y = val - *comp;
        let t = *sum + y;
        *comp = t - *sum - y;
        if comp.is_nan() {
            *comp = 0.0;
        }
        *sum = t;
    }
    sums
}
