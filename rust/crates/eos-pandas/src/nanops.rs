//! The reductions of a Series: `pandas/core/nanops.py` without bottleneck, as the
//! reference runs them (`nanops._USE_BOTTLENECK` is false: bottleneck is not installed).
//!
//! Every reduction works on a copy of the values in which pandas has replaced the
//! missing ones (`_get_values`): with 0 for `sum` and `mean`, with `-inf` for `max`,
//! `+inf` for `min`. The numpy reduction then runs over **all** positions, so a sum is
//! numpy's pairwise sum of the filled array, not of the values that are present.

use eos_numeric::np;

use crate::column::Column;
use crate::error::Error;
use crate::scalar::Scalar;
use crate::series::object_truth;

/// Returns the error of a reduction the port does not compute for a dtype.
fn not_ported(name: &str, column: &Column) -> Error {
    Error::NotPorted(format!("Series.{name} of {}", column.dtype().name()))
}

/// Returns the number of values that are not missing.
fn count_present(column: &Column) -> usize {
    (0..column.len()).filter(|&i| !column.is_na(i)).count()
}

/// Returns `nanops.check_below_min_count` for a reduction without an axis: the count is
/// that of the values present where pandas computed a mask (`skipna` of float64), else
/// the length.
fn below_min_count(len: usize, present: Option<usize>, min_count: usize) -> bool {
    min_count > 0 && present.unwrap_or(len) < min_count
}

/// Returns the float64 values with the missing ones replaced, where `skipna` asks for it.
fn filled(values: &[f64], skipna: bool, fill: f64) -> Vec<f64> {
    if skipna {
        values
            .iter()
            .map(|&x| if x.is_nan() { fill } else { x })
            .collect()
    } else {
        values.to_vec()
    }
}

/// Returns `Series.sum(skipna, min_count)` (`nanops.nansum`).
///
/// float64: the pairwise sum of the values with NaN replaced by 0, `np.float64`; below
/// `min_count` values `np.float64(nan)`. int64 and bool: the sum in int64 (it wraps),
/// `np.int64`; below `min_count` (counted as the length) the Python float NaN.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn sum(column: &Column, skipna: bool, min_count: usize) -> Result<Scalar, Error> {
    let len = column.len();
    match column {
        Column::Float64(values) => {
            let present = skipna.then(|| count_present(column));
            if below_min_count(len, present, min_count) {
                return Ok(Scalar::NpFloat64(f64::NAN));
            }
            Ok(Scalar::NpFloat64(np::sum(&filled(values, skipna, 0.0))))
        }
        Column::Int64(_) | Column::Bool(_) => {
            if below_min_count(len, None, min_count) {
                return Ok(Scalar::Float(f64::NAN));
            }
            Ok(Scalar::NpInt64(int_sum(column)))
        }
        _ => Err(not_ported("sum", column)),
    }
}

/// Returns the int64 sum of an int64 or bool column, wrapping like numpy.
fn int_sum(column: &Column) -> i64 {
    match column {
        Column::Int64(values) => values.iter().fold(0_i64, |s, &x| s.wrapping_add(x)),
        Column::Bool(values) => values
            .iter()
            .fold(0_i64, |s, &b| s.wrapping_add(i64::from(b))),
        _ => 0,
    }
}

/// Returns `Series.mean(skipna)` (`nanops.nanmean`).
///
/// float64: the sum of [`sum`] divided by the number of values present; none present
/// gives the Python float NaN. int64: `values.sum(dtype=float64)` (numpy converts in
/// chunks of 8192, `np::sum_converted`) divided by the length. bool: the int64 count of
/// `True` divided by the length. No values at all: the Python float NaN.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn mean(column: &Column, skipna: bool) -> Result<Scalar, Error> {
    if column.is_empty() && column.dtype().is_numeric() {
        return Ok(Scalar::Float(f64::NAN));
    }
    #[allow(clippy::cast_precision_loss)]
    match column {
        Column::Float64(values) => {
            let count = if skipna {
                count_present(column)
            } else {
                values.len()
            } as f64;
            let total = np::sum(&filled(values, skipna, 0.0));
            if count > 0.0 {
                Ok(Scalar::NpFloat64(total / count))
            } else {
                Ok(Scalar::Float(f64::NAN))
            }
        }
        Column::Int64(values) => {
            let converted: Vec<f64> = values.iter().map(|&x| x as f64).collect();
            Ok(Scalar::NpFloat64(
                np::sum_converted(&converted) / values.len() as f64,
            ))
        }
        Column::Bool(values) => Ok(Scalar::NpFloat64(
            int_sum(column) as f64 / values.len() as f64,
        )),
        _ => Err(not_ported("mean", column)),
    }
}

/// Returns the values as numpy's `ndarray.partition(kth)` leaves them ([`np::partition`]).
///
/// The kth that `np.median` and `np.quantile` pass are inside values that are not
/// empty; where the partition fails (no values) the values stay as they were, and the
/// caller finds no element at the kth.
fn partitioned(values: &[f64], kth: &[isize]) -> Vec<f64> {
    let mut values = values.to_vec();
    // An error leaves `values` as they were, which the doc above states.
    let _ = np::partition(&mut values, kth);
    values
}

/// Returns the length as numpy's `npy_intp`.
fn signed(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// Returns `np.median` of values without NaN (`_median` of numpy 2.4.6): the values
/// partitioned at the middle (two kth for an even length) and at `-1`, then `np.mean` of
/// the middle value or of the two middle values (their sum halved), so the median of
/// `[-0.0]` is `0.0`. Which of two equal zeros is in the middle follows the partition.
fn median_of(values: &[f64]) -> f64 {
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    let middle = n.div_euclid(2);
    let half = signed(middle);
    let (kth, low) = if n.rem_euclid(2) == 1 {
        (vec![half, -1], middle)
    } else {
        (
            vec![half.saturating_sub(1), half, -1],
            middle.saturating_sub(1),
        )
    };
    partitioned(values, &kth)
        .get(low..=middle)
        .map_or(f64::NAN, np::mean)
}

/// Returns `Series.median(skipna)` (`nanops.nanmedian`): `np.nanmedian` of the values
/// present, `np.float64`. int64 and bool are converted to float64 first. No values: the
/// Python float NaN; none present: `np.float64(nan)`; `skipna=False` with a NaN:
/// `np.float64(nan)`.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn median(column: &Column, skipna: bool) -> Result<Scalar, Error> {
    let Some(values) = column.to_f64() else {
        return Err(not_ported("median", column));
    };
    if values.is_empty() {
        return Ok(Scalar::Float(f64::NAN));
    }
    if !skipna && values.iter().any(|x| x.is_nan()) {
        return Ok(Scalar::NpFloat64(f64::NAN));
    }
    let present: Vec<f64> = values.iter().copied().filter(|x| !x.is_nan()).collect();
    Ok(Scalar::NpFloat64(median_of(&present)))
}

/// Returns `np.quantile(values, q)` with the method `linear` of numpy 2.4.6
/// (`numpy/lib/_function_base_impl.py:_quantile`) for values without NaN.
///
/// The virtual index is `(n - 1) * q`; the neighbours are `floor` of it and the next
/// position, both the last value from `n - 1` on (where the weight is then
/// `index + 1`), both the first below 0. `_lerp` computes `a + (b - a) * t`, and
/// `b - (b - a) * (1 - t)` for `t >= 0.5`.
///
/// # Errors
///
/// `ValueError("Quantiles must be in the range [0, 1]")` for `q` outside `[0, 1]` or
/// NaN, checked first (`_quantile_is_valid`); `IndexError("index -1 is out of bounds for
/// axis 0 with size 0")` for no values, as numpy's partition raises it.
pub fn numpy_quantile(values: &[f64], q: f64) -> Result<f64, Error> {
    if !(0.0..=1.0).contains(&q) {
        return Err(Error::Value(
            "Quantiles must be in the range [0, 1]".to_owned(),
        ));
    }
    let n = values.len();
    #[allow(clippy::cast_precision_loss)]
    let virtual_index = (n as f64 - 1.0) * q;
    let neighbours = Neighbours::new(virtual_index, n);
    let part = partitioned(values, &neighbours.kth());
    let at = |raw: isize| {
        part.get(Neighbours::position(raw, n))
            .copied()
            .ok_or_else(|| {
                Error::Index(format!(
                    "index -1 is out of bounds for axis 0 with size {n}"
                ))
            })
    };
    let last = at(-1)?;
    if last.is_nan() {
        return Ok(last);
    }
    Ok(lerp(
        at(neighbours.previous)?,
        at(neighbours.next)?,
        neighbours.gamma,
    ))
}

/// The neighbours of a virtual index as numpy's `_get_indexes` gives them: `-1` (the
/// last value) for both from `n - 1` on and for NaN, `0` for both below 0, and the weight
/// (`_get_gamma`).
struct Neighbours {
    previous: isize,
    next: isize,
    gamma: f64,
}

impl Neighbours {
    fn new(virtual_index: f64, n: usize) -> Self {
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
        Self {
            previous,
            next,
            gamma,
        }
    }

    /// The kth of the partition: `np.unique(np.concatenate(([0, -1], previous, next)))`,
    /// unique before numpy adds the length to `-1`.
    fn kth(&self) -> Vec<isize> {
        let mut kth = vec![-1, 0, self.previous, self.next];
        kth.sort_unstable();
        kth.dedup();
        kth
    }

    /// The position of a neighbour in values of length `n`: a negative one is the last
    /// (`usize::MAX`, past the end, for no values).
    fn position(raw: isize, n: usize) -> usize {
        usize::try_from(raw).unwrap_or_else(|_| n.wrapping_sub(1))
    }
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

/// numpy's `_lerp` of int64 neighbours: the difference in int64 (it wraps), then float.
#[allow(clippy::cast_precision_loss)]
fn lerp_int(a: i64, b: i64, t: f64) -> f64 {
    let diff = b.wrapping_sub(a) as f64;
    if t >= 0.5 {
        b as f64 - diff * (1.0 - t)
    } else {
        a as f64 + diff * t
    }
}

/// Returns `Series.quantile(q)` with the default interpolation `linear`, `np.float64`:
/// [`numpy_quantile`] of the values present (`array_algos/quantile.py`), NaN for none.
/// int64 values interpolate between int64 neighbours (`lerp_int`).
///
/// # Errors
///
/// `ValueError("percentiles should all be in the interval [0, 1]")` for `q` outside it
/// or NaN; [`Error::NotPorted`] for other dtypes.
pub fn quantile(column: &Column, q: f64) -> Result<Scalar, Error> {
    if !(0.0..=1.0).contains(&q) {
        return Err(Error::Value(
            "percentiles should all be in the interval [0, 1]".to_owned(),
        ));
    }
    match column {
        Column::Float64(values) => {
            let present: Vec<f64> = values.iter().copied().filter(|x| !x.is_nan()).collect();
            if present.is_empty() {
                return Ok(Scalar::NpFloat64(f64::NAN));
            }
            Ok(Scalar::NpFloat64(numpy_quantile(&present, q)?))
        }
        Column::Int64(values) => {
            if values.is_empty() {
                return Ok(Scalar::NpFloat64(f64::NAN));
            }
            let mut sorted = values.clone();
            sorted.sort_unstable();
            #[allow(clippy::cast_precision_loss)]
            let virtual_index = (values.len() as f64 - 1.0) * q;
            let n = values.len();
            let neighbours = Neighbours::new(virtual_index, n);
            let at = |raw: isize| sorted.get(Neighbours::position(raw, n)).copied();
            match (at(neighbours.previous), at(neighbours.next)) {
                (Some(previous), Some(next)) => Ok(Scalar::NpFloat64(lerp_int(
                    previous,
                    next,
                    neighbours.gamma,
                ))),
                _ => Ok(Scalar::NpFloat64(f64::NAN)),
            }
        }
        _ => Err(not_ported("quantile", column)),
    }
}

/// Returns `nanops.nanvar(values, ddof)` as a float, the variance of [`var`].
fn variance(values: &[f64], mask: Option<&[bool]>, ddof: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = match mask {
        Some(mask) => mask.iter().filter(|&&m| !m).count(),
        None => values.len(),
    } as f64;
    #[allow(clippy::cast_precision_loss)]
    let ddof = ddof as f64;
    let (count, d) = if count <= ddof {
        (f64::NAN, f64::NAN)
    } else {
        (count, count - ddof)
    };
    let zeroed: Vec<f64> = match mask {
        Some(mask) => values
            .iter()
            .zip(mask)
            .map(|(&x, &m)| if m { 0.0 } else { x })
            .collect(),
        None => values.to_vec(),
    };
    let avg = np::sum(&zeroed) / count;
    let squares: Vec<f64> = zeroed
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            if mask.is_some_and(|m| m.get(i) == Some(&true)) {
                0.0
            } else {
                let d = avg - x;
                d * d
            }
        })
        .collect();
    np::sum(&squares) / d
}

/// Returns `Series.var(ddof, skipna)` (`nanops.nanvar`), `np.float64`.
///
/// `avg = sum / count`, then the pairwise sum of `(avg - x) ** 2` (numpy's square is
/// `x * x`) with 0 at the missing places, divided by `count - ddof`; NaN if `count <=
/// ddof`; no values at all: the Python float NaN. int64 is converted to float64 first; bool is
/// summed as 0 and 1.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn var(column: &Column, ddof: usize, skipna: bool) -> Result<Scalar, Error> {
    let Some(values) = column.to_f64() else {
        return Err(not_ported("var", column));
    };
    if values.is_empty() {
        return Ok(Scalar::Float(f64::NAN));
    }
    let mask = (skipna && matches!(column, Column::Float64(_))).then(|| column.na_mask());
    Ok(Scalar::NpFloat64(variance(&values, mask.as_deref(), ddof)))
}

/// Returns `Series.std(ddof, skipna)`: `np.sqrt` of [`var`], `np.float64`.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn std(column: &Column, ddof: usize, skipna: bool) -> Result<Scalar, Error> {
    match var(column, ddof, skipna)? {
        Scalar::NpFloat64(v) => Ok(Scalar::NpFloat64(v.sqrt())),
        other => Ok(other),
    }
}

/// Which extreme a reduction looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extreme {
    /// `max`.
    Max,
    /// `min`.
    Min,
}

/// Returns `Series.max(skipna)` or `Series.min(skipna)` (`nanops._nanminmax`).
///
/// float64: NaN replaced by `-inf` (`max`) or `+inf` (`min`), then numpy's `max` of all
/// positions (`np::max`, whose zero of two signs depends on the positions), `np.float64`;
/// `np.float64(nan)` if no value is present. int64 `np.int64`, bool `np.bool_`. No values
/// at all: the Python float NaN.
///
/// `stride` is the step of the values in pandas' array ([`crate::Series::stride`]). pandas
/// replaces NaN in a copy, whose values are next to each other; without a NaN to replace,
/// or with `skipna=False`, numpy reduces the view itself, with its strided loop
/// ([`np::max_strided`]) if the step is not 1, negative steps included.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn extreme(
    column: &Column,
    which: Extreme,
    skipna: bool,
    stride: isize,
) -> Result<Scalar, Error> {
    if column.is_empty() && column.dtype().is_numeric() {
        return Ok(Scalar::Float(f64::NAN));
    }
    match column {
        Column::Float64(values) => {
            let fill = match which {
                Extreme::Max => f64::NEG_INFINITY,
                Extreme::Min => f64::INFINITY,
            };
            let view = stride != 1 && !(skipna && values.iter().any(|x| x.is_nan()));
            let values = filled(values, skipna, fill);
            let result = match (which, view) {
                (Extreme::Max, false) => np::max(&values),
                (Extreme::Min, false) => np::min(&values),
                (Extreme::Max, true) => np::max_strided(&values),
                (Extreme::Min, true) => np::min_strided(&values),
            }
            .unwrap_or(f64::NAN);
            if skipna && count_present(column) == 0 {
                return Ok(Scalar::NpFloat64(f64::NAN));
            }
            Ok(Scalar::NpFloat64(result))
        }
        Column::Int64(values) => {
            let result = match which {
                Extreme::Max => values.iter().copied().max(),
                Extreme::Min => values.iter().copied().min(),
            };
            Ok(Scalar::NpInt64(result.unwrap_or(0)))
        }
        Column::Bool(values) => {
            let result = match which {
                Extreme::Max => values.iter().any(|&b| b),
                Extreme::Min => values.iter().all(|&b| b),
            };
            Ok(Scalar::NpBool(result))
        }
        _ => Err(not_ported(
            match which {
                Extreme::Max => "max",
                Extreme::Min => "min",
            },
            column,
        )),
    }
}

/// Returns `Series.count()`: the number of values present, `np.int64`.
#[must_use]
pub fn count(column: &Column) -> Scalar {
    Scalar::NpInt64(i64::try_from(count_present(column)).unwrap_or(i64::MAX))
}

/// Returns `Series.all(skipna)` or `Series.any(skipna)`, `np.bool_`: a float is true if
/// it is not 0; NaN is replaced by `True` (`all`) or `False` (`any`) with `skipna`, and is
/// true without it.
///
/// Object and `str` take the same fill for their missing values with `skipna`
/// (`nanops._get_values`), then numpy's object cast to bool, Python's truth of each
/// value: `None` is false and NaN true without `skipna`; a missing value of `str` is NaN.
///
/// # Errors
///
/// [`Error::NotPorted`] for other dtypes.
pub fn all_any(column: &Column, all: bool, skipna: bool) -> Result<Scalar, Error> {
    let truth: Vec<bool> = match column {
        Column::Float64(values) => values
            .iter()
            .map(|&x| if skipna && x.is_nan() { all } else { x != 0.0 })
            .collect(),
        Column::Int64(values) => values.iter().map(|&x| x != 0).collect(),
        Column::Bool(values) => values.clone(),
        Column::Object(values) => values
            .iter()
            .map(|v| {
                if skipna && v.is_na() {
                    all
                } else {
                    object_truth(v)
                }
            })
            .collect(),
        Column::Str(values) => values
            .iter()
            .map(|v| v.as_ref().map_or(!skipna || all, |s| !s.is_empty()))
            .collect(),
        _ => return Err(not_ported(if all { "all" } else { "any" }, column)),
    };
    Ok(Scalar::NpBool(if all {
        truth.iter().all(|&b| b)
    } else {
        truth.iter().any(|&b| b)
    }))
}
