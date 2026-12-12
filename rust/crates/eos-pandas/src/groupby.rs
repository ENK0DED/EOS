//! `Series.groupby(keys)` with the aggregations the reference uses
//! (`pandas/core/groupby/`, the Cython kernels of `pandas/_libs/groupby.pyx`).

use eos_numeric::np;

use crate::column::Column;
use crate::error::Error;
use crate::index::{Index, compare, same_label};
use crate::scalar::Scalar;
use crate::series::Series;

/// The groups of a Series: one code per value, the keys in their sorted order.
#[derive(Clone, Debug, PartialEq)]
pub struct Groups {
    /// The group of each value, `None` for a missing key (`dropna=True` leaves it out).
    pub codes: Vec<Option<usize>>,
    /// The keys, sorted (`sort=True`), as the index of an aggregation.
    pub keys: Index,
}

/// Returns the groups of `keys` (`factorize(keys, sort=True)` with missing keys left
/// out).
///
/// # Errors
///
/// [`Error::NotPorted`] for keys that do not compare.
pub fn group(keys: &Column, name: Scalar) -> Result<Groups, Error> {
    let n = keys.len();
    let mut uniques: Vec<usize> = Vec::new();
    let mut first_code: Vec<Option<usize>> = Vec::with_capacity(n);
    for i in 0..n {
        if keys.is_na(i) {
            first_code.push(None);
            continue;
        }
        match uniques.iter().position(|&u| same_label(keys, u, keys, i)) {
            Some(c) => first_code.push(Some(c)),
            None => {
                uniques.push(i);
                first_code.push(Some(uniques.len() - 1));
            }
        }
    }
    let mut order: Vec<usize> = (0..uniques.len()).collect();
    let mut failed = false;
    order.sort_by(|&a, &b| {
        compare(keys, uniques[a], uniques[b]).unwrap_or_else(|| {
            failed = true;
            std::cmp::Ordering::Equal
        })
    });
    if failed {
        return Err(Error::NotPorted(
            "group keys that do not compare".to_owned(),
        ));
    }
    let mut rank = vec![0; uniques.len()];
    for (r, &c) in order.iter().enumerate() {
        rank[c] = r;
    }
    let codes = first_code.iter().map(|c| c.map(|c| rank[c])).collect();
    let sorted: Vec<usize> = order.iter().map(|&c| uniques[c]).collect();
    Ok(Groups {
        codes,
        keys: Index::new(keys.take(&sorted), name),
    })
}

/// An aggregation of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aggregation {
    /// `sum()`: `group_sum`, a Kahan sum for floats.
    Sum,
    /// `mean()`: `group_mean`, a Kahan sum divided by the count.
    Mean,
    /// `count()`: the values present, int64.
    Count,
    /// `size()`: all values, int64.
    Size,
}

/// Returns the Kahan sums and counts of `group_sum` (`reset` of the compensation when
/// it is not finite) or of `group_mean` (when it is NaN).
fn kahan(
    values: &[f64],
    codes: &[Option<usize>],
    groups: usize,
    mean: bool,
) -> (Vec<f64>, Vec<i64>) {
    let mut sums = vec![0.0_f64; groups];
    let mut compensation = vec![0.0_f64; groups];
    let mut nobs = vec![0_i64; groups];
    for (i, &code) in codes.iter().enumerate() {
        let Some(g) = code else { continue };
        let val = values[i];
        if val.is_nan() {
            continue;
        }
        nobs[g] += 1;
        let y = val - compensation[g];
        let t = sums[g] + y;
        compensation[g] = t - sums[g] - y;
        let reset = if mean {
            compensation[g].is_nan()
        } else {
            !compensation[g].is_finite()
        };
        if reset {
            compensation[g] = 0.0;
        }
        sums[g] = t;
    }
    (sums, nobs)
}

/// Returns the sums of `np.add.reduceat` over the groups if pandas takes that path
/// (`BaseGrouper._reduceat_aggregate`): the codes do not decrease (missing keys first),
/// some value has a key, and no float64 value is NaN. Groups without values sum to 0.
fn reduceat_sums(values: &[f64], codes: &[Option<usize>], groups: usize) -> Option<Vec<f64>> {
    let missing = codes.iter().take_while(|c| c.is_none()).count();
    let present: Vec<usize> = codes[missing..]
        .iter()
        .map(|c| c.ok_or(()))
        .collect::<Result<_, _>>()
        .ok()?;
    if present.is_empty()
        || present.windows(2).any(|w| w[1] < w[0])
        || values.iter().any(|x| x.is_nan())
    {
        return None;
    }
    let values = &values[missing..];
    let starts: Vec<isize> = (0..present.len())
        .filter(|&i| i == 0 || present[i] != present[i - 1])
        .map(|i| isize::try_from(i).unwrap_or(isize::MAX))
        .collect();
    let segments = np::add_reduceat(values, &starts).ok()?;
    let mut sums = vec![0.0; groups];
    for (&start, sum) in starts.iter().zip(segments) {
        sums[present[usize::try_from(start).unwrap_or(0)]] = sum;
    }
    Some(sums)
}

/// Returns the number of values of each group.
fn size_of_groups(codes: &[Option<usize>], groups: usize) -> Vec<i64> {
    let mut sizes = vec![0_i64; groups];
    for &g in codes.iter().flatten() {
        sizes[g] += 1;
    }
    sizes
}

/// Returns `series.groupby(keys).<aggregation>()` with `sort=True` and `dropna=True`:
/// a Series indexed by the sorted keys (named like the keys), named like the Series.
///
/// float64 `sum` and `mean` of sorted keys without NaN values are `np.add.reduceat` over
/// the groups ([`np::add_reduceat`], pandas' `_reduceat_aggregate`); otherwise they add
/// with Kahan's compensation in the order of the values (`group_sum`, `group_mean`).
/// int64 `sum` adds in int64, int64 `mean` converts to float64 first; a group of NaN only
/// has the sum 0.0 and the mean NaN.
///
/// # Errors
///
/// `ValueError("Grouper and axis must be same length")`; [`Error::NotPorted`] for other
/// dtypes and keys that do not compare.
pub fn aggregate(
    series: &Series,
    keys: &Column,
    keys_name: Scalar,
    how: Aggregation,
) -> Result<Series, Error> {
    if keys.len() != series.len() {
        return Err(Error::Value(
            "Grouper and axis must be same length".to_owned(),
        ));
    }
    let groups = group(keys, keys_name)?;
    let n = groups.keys.len();
    let values = match how {
        Aggregation::Size | Aggregation::Count => {
            let mut counts = vec![0_i64; n];
            for (i, code) in groups.codes.iter().enumerate() {
                if let Some(g) = code
                    && (how == Aggregation::Size || !series.values.is_na(i))
                {
                    counts[*g] += 1;
                }
            }
            Column::Int64(counts)
        }
        Aggregation::Sum => match &series.values {
            Column::Float64(v) => Column::Float64(
                reduceat_sums(v, &groups.codes, n)
                    .unwrap_or_else(|| kahan(v, &groups.codes, n, false).0),
            ),
            Column::Int64(v) => {
                let mut sums = vec![0_i64; n];
                for (i, code) in groups.codes.iter().enumerate() {
                    if let Some(g) = code {
                        sums[*g] = sums[*g].wrapping_add(v[i]);
                    }
                }
                Column::Int64(sums)
            }
            other => {
                return Err(Error::NotPorted(format!(
                    "groupby sum of {}",
                    other.dtype().name()
                )));
            }
        },
        Aggregation::Mean => {
            let floats = match &series.values {
                Column::Float64(_) | Column::Int64(_) => series.values.to_f64().unwrap_or_default(),
                other => {
                    return Err(Error::NotPorted(format!(
                        "groupby mean of {}",
                        other.dtype().name()
                    )));
                }
            };
            let (sums, nobs) = match reduceat_sums(&floats, &groups.codes, n) {
                // Without NaN every value of a group counts.
                Some(sums) => (sums, size_of_groups(&groups.codes, n)),
                None => kahan(&floats, &groups.codes, n, true),
            };
            #[allow(clippy::cast_precision_loss)]
            Column::Float64(
                sums.iter()
                    .zip(&nobs)
                    .map(|(&s, &c)| if c == 0 { f64::NAN } else { s / c as f64 })
                    .collect(),
            )
        }
    };
    // pandas 3 names `size()` like the Series, too.
    let name = series.name.clone();
    Ok(Series {
        values,
        index: groups.keys,
        name,
    })
}

/// Returns `series.groupby(keys).transform("mean")`: the mean of each value's group in
/// its place, NaN for a missing key, with the index and name of the Series.
///
/// # Errors
///
/// See [`aggregate`].
pub fn transform_mean(series: &Series, keys: &Column) -> Result<Series, Error> {
    let means = aggregate(series, keys, Scalar::None, Aggregation::Mean)?;
    let groups = group(keys, Scalar::None)?;
    let Column::Float64(m) = &means.values else {
        return Err(Error::NotPorted("transform of other dtypes".to_owned()));
    };
    let values = groups
        .codes
        .iter()
        .map(|c| c.map_or(f64::NAN, |g| m[g]))
        .collect();
    Ok(series.with_values(Column::Float64(values)))
}
