//! The pandas operations of `DataSequence.key_to_series` on a numeric series:
//! `series.resample(freq, origin=origin).first()/.mean()`, the one-second expansion of
//! `interval_mean` (`resample("1s").ffill()`), `interpolate("time")`, `ffill`, `bfill` and
//! `truncate`.
//!
//! Bins follow `_adjust_dates_anchored` of pandas for a `Tick` frequency with
//! `closed="left"` and `label="left"`; `mean` sums with the Kahan compensation of
//! `group_mean`; `interpolate("time")` is `np.interp` over the int64 instants.

use crate::error::{DataError, Result};
use crate::series::{Column, Numeric};
use crate::timestamp::floor_div;

/// The most output bins the port computes. A
/// longer result is refused with `NotSupported` (pandas would allocate it).
pub const MAX_BINS: i64 = 2_000_000;
// Preserve numpy's reduction order on short queries. For longer histories,
// sum runs of equal one-second values without expanding them into a vector.
const EXACT_SECONDS: i64 = 7 * 86_400;

const US_PER_SECOND: i64 = 1_000_000;

/// The left edges of the bins over `[first, last]` for frequency `freq` (µs) anchored at
/// `origin` (µs).
///
/// # Errors
///
/// `NotSupported` beyond [`MAX_BINS`] bins.
pub fn bin_edges(first: i64, last: i64, freq: i64, origin: i64) -> Result<(i64, i64)> {
    if freq <= 0 {
        return Err(DataError::value("Frequency must be positive"));
    }
    let offset = (i128::from(first) - i128::from(origin)).rem_euclid(i128::from(freq));
    let start = i64::try_from(i128::from(first) - offset)
        .map_err(|_| DataError::not_supported("bin start overflow"))?;
    let span = last
        .checked_sub(start)
        .ok_or_else(|| DataError::not_supported("bin span overflow"))?;
    let bins = (span / freq)
        .checked_add(1)
        .ok_or_else(|| DataError::not_supported("bin count overflow"))?;
    if bins > MAX_BINS {
        return Err(DataError::not_supported(format!(
            "a resampled series of {bins} bins (the port computes at most {MAX_BINS})"
        )));
    }
    Ok((start, bins))
}

/// The result of an aggregation: labels and values.
pub struct Resampled {
    /// The bin labels in µs.
    pub index: Vec<i64>,
    /// The values.
    pub values: Column,
}

/// Kahan sum of `group_mean` for one bin.
#[derive(Default, Clone, Copy)]
struct KahanMean {
    sum: f64,
    compensation: f64,
    count: u64,
}

impl KahanMean {
    fn add(&mut self, value: f64) {
        self.add_run(value, 1);
    }

    #[allow(clippy::cast_precision_loss)]
    fn add_run(&mut self, value: f64, seconds: u64) {
        if value.is_nan() || seconds == 0 {
            return;
        }
        self.count += seconds;
        let y = value * seconds as f64 - self.compensation;
        let t = self.sum + y;
        self.compensation = t - self.sum - y;
        if self.compensation.is_nan() {
            self.compensation = 0.0;
        }
        self.sum = t;
    }

    #[allow(clippy::cast_precision_loss)]
    fn mean(self) -> f64 {
        if self.count == 0 {
            f64::NAN
        } else {
            self.sum / self.count as f64
        }
    }
}

fn labels(start: i64, bins: i64, freq: i64) -> Vec<i64> {
    (0..bins).map(|i| start + i * freq).collect()
}

/// The bin of each instant.
fn bin_of(t: i64, start: i64, freq: i64) -> usize {
    usize::try_from(floor_div(t - start, freq)).unwrap_or(0)
}

/// `series.resample(freq, origin=origin).first()` of a numeric series (sorted index).
///
/// # Errors
///
/// `NotSupported` beyond [`MAX_BINS`] bins.
pub fn first(index: &[i64], values: &Column, freq: i64, origin: i64) -> Result<Resampled> {
    if index.len() != values.len() {
        return Err(DataError::value("Series index and value lengths differ"));
    }
    let (Some(&lo), Some(&hi)) = (index.first(), index.last()) else {
        return Ok(Resampled {
            index: Vec::new(),
            values: values.clone(),
        });
    };
    let (start, bins) = bin_edges(lo, hi, freq, origin)?;
    let n = usize::try_from(bins).unwrap_or(0);
    let floats = values.as_floats();
    let mut chosen: Vec<Option<usize>> = vec![None; n];
    for (pos, t) in index.iter().enumerate() {
        let b = bin_of(*t, start, freq);
        if let Some(slot) = chosen.get_mut(b)
            && slot.is_none()
            && !floats.get(pos).is_some_and(|f| f.is_nan())
        {
            *slot = Some(pos);
        }
    }
    let complete = chosen.iter().all(Option::is_some);
    let out = match values {
        Column::Int(v) if complete => Column::Int(
            chosen
                .iter()
                .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(0))
                .collect(),
        ),
        Column::Bool(v) if complete => Column::Bool(
            chosen
                .iter()
                .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(false))
                .collect(),
        ),
        _ => Column::Float(
            chosen
                .iter()
                .map(|p| p.and_then(|p| floats.get(p).copied()).unwrap_or(f64::NAN))
                .collect(),
        ),
    };
    Ok(Resampled {
        index: labels(start, bins, freq),
        values: out,
    })
}

/// `pairwise_sum_DOUBLE` of numpy: blocks of eight accumulators up to 128 values, halves
/// above (the depth is at most 64).
#[must_use]
pub fn pairwise_sum(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0;
        for v in a {
            res += *v;
        }
        return res;
    }
    if n <= 128 {
        let mut r = [0.0_f64; 8];
        r.copy_from_slice(a.get(..8).unwrap_or(&[0.0; 8]));
        let full = n - n % 8;
        let mut i = 8;
        while i < full {
            for (j, slot) in r.iter_mut().enumerate() {
                *slot += a.get(i + j).copied().unwrap_or(0.0);
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        for v in a.get(i..).unwrap_or(&[]) {
            res += *v;
        }
        return res;
    }
    let mut n2 = n / 2;
    n2 -= n2 % 8;
    let (left, right) = a.split_at(n2);
    pairwise_sum(left) + pairwise_sum(right)
}

/// The mean of one bin as `np.add.reduceat` gives it: the first value plus the pairwise
/// sum of the others, divided by the count.
#[allow(clippy::cast_precision_loss)]
fn reduceat_mean(segment: &[f64]) -> f64 {
    let Some((first, rest)) = segment.split_first() else {
        return f64::NAN;
    };
    (*first + pairwise_sum(rest)) / segment.len() as f64
}

// A streaming resample for ordered database scans. pandas switches *all*
// means to compensated summation if even the last value is NaN, so preserve
// both reductions until the end. Only the current bin needs source samples.
enum Bins {
    First {
        values: Vec<Numeric>,
        all_bool: bool,
        all_int: bool,
    },
    Mean {
        segment: Vec<f64>,
        reduced: Vec<f64>,
        compensated: Vec<f64>,
        sum: KahanMean,
        any_nan: bool,
    },
    Interval {
        index: Vec<i64>,
        values: Vec<f64>,
    },
    Runs(Runs),
}

pub(crate) struct Aggregation {
    start: i64,
    freq: i64,
    bins: Bins,
}

impl Aggregation {
    pub(crate) fn new(method: &str, first: i64, freq: i64, origin: i64) -> Result<Self> {
        let bins = match method {
            "first" => Bins::First {
                values: Vec::new(),
                all_bool: true,
                all_int: true,
            },
            "mean" => Bins::Mean {
                segment: Vec::new(),
                reduced: Vec::new(),
                compensated: Vec::new(),
                sum: KahanMean::default(),
                any_nan: false,
            },
            _ => Bins::Interval {
                index: Vec::new(),
                values: Vec::new(),
            },
        };
        let first = if matches!(bins, Bins::Interval { .. }) {
            whole_second(first)?
        } else {
            first
        };
        let (start, _) = bin_edges(first, first, freq, origin)?;
        Ok(Self { start, freq, bins })
    }

    pub(crate) fn push(&mut self, time: i64, value: Numeric, boolean: bool) -> Result<()> {
        let label = if matches!(self.bins, Bins::Interval { .. } | Bins::Runs(_)) {
            whole_second(time)?
        } else {
            time
        };
        if label < self.start {
            return Err(DataError::value("Unordered resampling timestamps"));
        }
        let (_, count) = bin_edges(self.start, label, self.freq, self.start)?;
        let bin = (count - 1) as usize;
        match &mut self.bins {
            Bins::First {
                values,
                all_bool,
                all_int,
            } => {
                *all_bool &= boolean;
                *all_int &= matches!(value, Numeric::Int(_));
                values.resize(bin + 1, Numeric::Nan);
                if matches!(values[bin], Numeric::Nan) {
                    values[bin] = value;
                }
            }
            Bins::Mean {
                segment,
                reduced,
                compensated,
                sum,
                any_nan,
            } => {
                if bin > reduced.len() {
                    reduced.push(reduceat_mean(segment));
                    compensated.push(sum.mean());
                    reduced.resize(bin, f64::NAN);
                    compensated.resize(bin, f64::NAN);
                    segment.clear();
                    *sum = KahanMean::default();
                }
                let x = value.as_float();
                *any_nan |= x.is_nan();
                if !*any_nan {
                    if segment.len() >= crate::store::MAX_RANGE_BYTES / size_of::<f64>() {
                        return Err(crate::store::range_too_large());
                    }
                    segment.push(x);
                }
                sum.add(x);
            }
            Bins::Interval { index, values } => {
                // At most one observation per second. Once the seven-day
                // exact window is exceeded, release the prefix and continue
                // from the same accumulator across all subsequent pages.
                index.push(time);
                values.push(value.as_float());
                let first = whole_second(index[0])?;
                if label - first >= EXACT_SECONDS * US_PER_SECOND {
                    let mut runs = Runs::new(first, self.start, self.freq);
                    for (&t, &v) in index.iter().zip(values.iter()) {
                        runs.push(t, v);
                    }
                    self.bins = Bins::Runs(runs);
                }
            }
            Bins::Runs(runs) => runs.push(time, value.as_float()),
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Resampled> {
        let values = match self.bins {
            Bins::First {
                values,
                all_bool,
                all_int,
            } => {
                if all_int && values.iter().all(|v| matches!(v, Numeric::Int(_))) {
                    let ints = values.into_iter().filter_map(|v| match v {
                        Numeric::Int(i) => Some(i),
                        _ => None,
                    });
                    if all_bool {
                        Column::Bool(ints.map(|i| i != 0).collect())
                    } else {
                        Column::Int(ints.collect())
                    }
                } else {
                    Column::Float(values.into_iter().map(Numeric::as_float).collect())
                }
            }
            Bins::Mean {
                segment,
                mut reduced,
                mut compensated,
                sum,
                any_nan,
            } => {
                if any_nan {
                    compensated.push(sum.mean());
                    Column::Float(compensated)
                } else {
                    reduced.push(reduceat_mean(&segment));
                    Column::Float(reduced)
                }
            }
            Bins::Runs(runs) => Column::Float(runs.finish()),
            Bins::Interval { index, values } => {
                return interval_mean(&index, &Column::Float(values), self.freq, self.start);
            }
        };
        Ok(Resampled {
            index: labels(self.start, values.len() as i64, self.freq),
            values,
        })
    }
}

/// The means of the bins of sorted values: `np.add.reduceat` per bin when no value is NaN
/// (`_reduceat_aggregate` of pandas), else the Kahan sums of `group_mean` skipping NaN.
fn bin_means(bins: &[usize], values: &[f64], n: usize) -> Vec<f64> {
    let any_nan = values.iter().any(|v| v.is_nan());
    if any_nan {
        let mut sums = vec![KahanMean::default(); n];
        for (b, v) in bins.iter().zip(values) {
            if let Some(sum) = sums.get_mut(*b) {
                sum.add(*v);
            }
        }
        return sums.into_iter().map(KahanMean::mean).collect();
    }
    let mut out = vec![f64::NAN; n];
    let mut lo = 0;
    while lo < values.len() {
        let b = bins.get(lo).copied().unwrap_or(0);
        let mut hi = lo;
        while bins.get(hi) == Some(&b) {
            hi += 1;
        }
        if let (Some(slot), Some(segment)) = (out.get_mut(b), values.get(lo..hi)) {
            *slot = reduceat_mean(segment);
        }
        lo = hi;
    }
    out
}

/// `series.resample(freq, origin=origin).mean()` of a numeric series.
///
/// # Errors
///
/// `NotSupported` beyond [`MAX_BINS`] bins.
pub fn mean(index: &[i64], values: &Column, freq: i64, origin: i64) -> Result<Resampled> {
    if index.len() != values.len() {
        return Err(DataError::value("Series index and value lengths differ"));
    }
    let (Some(&lo), Some(&hi)) = (index.first(), index.last()) else {
        return Ok(Resampled {
            index: Vec::new(),
            values: Column::Float(Vec::new()),
        });
    };
    let (start, bins) = bin_edges(lo, hi, freq, origin)?;
    let n = usize::try_from(bins).unwrap_or(0);
    let floats = values.as_floats();
    let of: Vec<usize> = index.iter().map(|t| bin_of(*t, start, freq)).collect();
    Ok(Resampled {
        index: labels(start, bins, freq),
        values: Column::Float(bin_means(&of, &floats, n)),
    })
}

/// The one-second expansion of `resample("1s").ffill()`: each label holds the last value at
/// or before it (NaN before the first).
struct Expansion<'a> {
    index: &'a [i64],
    floats: &'a [f64],
    pos: usize,
    current: f64,
}

impl Expansion<'_> {
    fn value_at(&mut self, label: i64) -> f64 {
        while self.index.get(self.pos).is_some_and(|t| *t <= label) {
            self.current = self.floats.get(self.pos).copied().unwrap_or(f64::NAN);
            self.pos += 1;
        }
        self.current
    }
}

fn whole_second(time: i64) -> Result<i64> {
    floor_div(time, US_PER_SECOND)
        .checked_mul(US_PER_SECOND)
        .ok_or_else(|| DataError::not_supported("interval mean timestamp overflow"))
}

// A source instant takes effect at the first whole second at or after it.
// Split runs only at a change or an output bin boundary, including missing
// readings that stop forward fill and fractional origins before 1970.
struct Runs {
    start: i128,
    freq: i128,
    label: i128,
    last: i64,
    current: f64,
    sum: KahanMean,
    means: Vec<f64>,
}

impl Runs {
    fn new(first: i64, start: i64, freq: i64) -> Self {
        Self {
            start: start.into(),
            freq: freq.into(),
            label: first.into(),
            last: first,
            current: f64::NAN,
            sum: KahanMean::default(),
            means: Vec::new(),
        }
    }

    fn extend_until(&mut self, stop: i128) {
        let step = i128::from(US_PER_SECOND);
        while self.label < stop {
            let end = self.start + (self.means.len() as i128 + 1) * self.freq;
            if self.label >= end {
                self.means.push(self.sum.mean());
                self.sum = KahanMean::default();
                continue;
            }
            let count = (stop.min(end) - self.label + step - 1) / step;
            self.sum.add_run(self.current, count as u64);
            self.label += count * step;
        }
    }

    fn push(&mut self, time: i64, value: f64) {
        self.extend_until(time.into());
        self.current = value;
        self.last = time;
    }

    fn finish(mut self) -> Vec<f64> {
        // Include the label at the last input second. A fractional final
        // change already consumed that label with the preceding reading.
        self.extend_until(i128::from(self.last) + 1);
        self.means.push(self.sum.mean());
        self.means
    }
}

fn run_means(index: &[i64], floats: &[f64], first: i64, start: i64, freq: i64) -> Vec<f64> {
    let mut runs = Runs::new(first, start, freq);
    for (&time, &value) in index.iter().zip(floats) {
        runs.push(time, value);
    }
    runs.finish()
}

/// `series.resample("1s").ffill().resample(freq, origin=origin).mean()`: the mean over
/// the seconds of each bin, each second holding the last value at or before it. The
/// seconds are produced one bin at a time.
///
/// # Errors
///
/// `NotSupported` for a span outside i64 microseconds or beyond [`MAX_BINS`] output bins.
pub fn interval_mean(index: &[i64], values: &Column, freq: i64, origin: i64) -> Result<Resampled> {
    if index.len() != values.len() {
        return Err(DataError::value("Series index and value lengths differ"));
    }
    let (Some(&lo), Some(&hi)) = (index.first(), index.last()) else {
        return Ok(Resampled {
            index: Vec::new(),
            values: Column::Float(Vec::new()),
        });
    };
    // The labels of `resample("1s")` (origin "start_day" is a whole second).
    let first_second = whole_second(lo)?;
    let last_second = whole_second(hi)?;
    let (start, bins) = bin_edges(first_second, last_second, freq, origin)?;
    let seconds = (last_second - first_second) / US_PER_SECOND + 1;
    let n = usize::try_from(bins).unwrap_or(0);
    let floats = values.as_floats();
    if seconds > EXACT_SECONDS {
        let labels = labels(start, bins, freq);
        let means = run_means(index, &floats, first_second, start, freq);
        return Ok(Resampled {
            index: labels,
            values: Column::Float(means),
        });
    }
    let expansion = |f: &mut dyn FnMut(usize, f64)| {
        let mut e = Expansion {
            index,
            floats: &floats,
            pos: 0,
            current: f64::NAN,
        };
        for k in 0..seconds {
            let label = first_second + k * US_PER_SECOND;
            f(bin_of(label, start, freq), e.value_at(label));
        }
    };
    let mut any_nan = false;
    expansion(&mut |_, v| any_nan |= v.is_nan());
    let mut out = vec![f64::NAN; n];
    if any_nan {
        let mut sums = vec![KahanMean::default(); n];
        expansion(&mut |b, v| {
            if let Some(sum) = sums.get_mut(b) {
                sum.add(v);
            }
        });
        out = sums.into_iter().map(KahanMean::mean).collect();
    } else {
        let mut segment: Vec<f64> = Vec::new();
        let mut current_bin: Option<usize> = None;
        expansion(&mut |b, v| {
            if current_bin != Some(b) {
                if let Some(done) = current_bin
                    && let Some(slot) = out.get_mut(done)
                {
                    *slot = reduceat_mean(&segment);
                }
                segment.clear();
                current_bin = Some(b);
            }
            segment.push(v);
        });
        if let Some(done) = current_bin
            && let Some(slot) = out.get_mut(done)
        {
            *slot = reduceat_mean(&segment);
        }
    }
    Ok(Resampled {
        index: labels(start, bins, freq),
        values: Column::Float(out),
    })
}

/// `np.interp(x, xp, fp)` for one `x` inside `[xp[0], xp[-1]]` or beyond (left and right
/// values are the end values).
fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let (Some(&x0), Some(&xn), Some(&y0), Some(&yn)) =
        (xp.first(), xp.last(), fp.first(), fp.last())
    else {
        return f64::NAN;
    };
    if x == xn {
        return yn;
    }
    if x > xn {
        return yn;
    }
    if x < x0 {
        return y0;
    }
    // The last j with xp[j] <= x.
    let j = xp.partition_point(|v| *v <= x).saturating_sub(1);
    let (Some(&xj), Some(&xj1), Some(&yj), Some(&yj1)) =
        (xp.get(j), xp.get(j + 1), fp.get(j), fp.get(j + 1))
    else {
        return yn;
    };
    if xj == x {
        return yj;
    }
    let slope = (yj1 - yj) / (xj1 - xj);
    let mut result = slope * (x - xj) + yj;
    if result.is_nan() {
        result = slope * (x - xj1) + yj1;
        if result.is_nan() && yj == yj1 {
            result = yj;
        }
    }
    result
}

/// `series.interpolate("time")` of a float column (other dtypes hold no NaN and stay):
/// NaN after the first valid value become `np.interp` of the instants; leading NaN stay.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn interpolate_time(index: &[i64], values: &Column) -> Column {
    let Column::Float(v) = values else {
        return values.clone();
    };
    let valid: Vec<usize> = (0..v.len())
        .filter(|i| v.get(*i).is_some_and(|f| !f.is_nan()))
        .collect();
    if valid.is_empty() || valid.len() == v.len() {
        return values.clone();
    }
    let xp: Vec<f64> = valid
        .iter()
        .filter_map(|i| index.get(*i))
        .map(|t| *t as f64)
        .collect();
    let fp: Vec<f64> = valid.iter().filter_map(|i| v.get(*i).copied()).collect();
    let first_valid = valid.first().copied().unwrap_or(0);
    let mut out = v.clone();
    for (i, slot) in out.iter_mut().enumerate() {
        if i > first_valid
            && slot.is_nan()
            && let Some(t) = index.get(i)
        {
            *slot = interp(*t as f64, &xp, &fp);
        }
    }
    Column::Float(out)
}

/// `series.ffill()`.
#[must_use]
pub fn ffill(values: &Column) -> Column {
    let Column::Float(v) = values else {
        return values.clone();
    };
    let mut last = f64::NAN;
    Column::Float(
        v.iter()
            .map(|f| {
                if !f.is_nan() {
                    last = *f;
                }
                last
            })
            .collect(),
    )
}

/// `series.bfill()`.
#[must_use]
pub fn bfill(values: &Column) -> Column {
    let Column::Float(v) = values else {
        return values.clone();
    };
    let mut next = f64::NAN;
    let mut out: Vec<f64> = v
        .iter()
        .rev()
        .map(|f| {
            if !f.is_nan() {
                next = *f;
            }
            next
        })
        .collect();
    out.reverse();
    Column::Float(out)
}

/// `series.truncate(before=before, after=after)` of a sorted index.
#[must_use]
pub fn truncate(
    index: &[i64],
    values: &Column,
    before: Option<i64>,
    after: Option<i64>,
) -> (Vec<i64>, Column) {
    let lo = before.map_or(0, |b| index.partition_point(|t| *t < b));
    let hi = after.map_or(index.len(), |a| index.partition_point(|t| *t <= a));
    let positions: Vec<usize> = (lo..hi.max(lo)).collect();
    let kept: Vec<i64> = positions
        .iter()
        .filter_map(|p| index.get(*p).copied())
        .collect();
    (kept, values.take(&positions))
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000_000;

    #[test]
    fn interpolates_like_pandas() {
        // [1, nan, nan, 4, nan] hourly -> [1, 2, 3, 4, 4]
        let index: Vec<i64> = (0..5).map(|i| i * H).collect();
        let values = Column::Float(vec![1.0, f64::NAN, f64::NAN, 4.0, f64::NAN]);
        let Column::Float(out) = interpolate_time(&index, &values) else {
            panic!("a float column");
        };
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0, 4.0]);
    }

    #[test]
    fn run_means_match_whole_second_sampling() -> Result<()> {
        let times = [-2_750_000, -1_000_000, 250_000, 4_000_000, 9_750_000];
        let values = Column::Float(vec![1.0, 3.0, f64::NAN, 9.0, 12.0]);
        for freq in [500_000, 2_500_000, 4_000_000] {
            let exact = interval_mean(&times, &values, freq, 125_000)?;
            let runs = run_means(
                &times,
                &values.as_floats(),
                -3_000_000,
                exact.index[0],
                freq,
            );
            assert_eq!(runs.len(), exact.index.len());
            for (a, b) in runs.into_iter().zip(exact.values.as_floats()) {
                assert!(a == b || a.is_nan() && b.is_nan());
            }
        }
        Ok(())
    }

    #[test]
    fn long_interval_mean_uses_run_lengths_and_refuses_overflow() -> Result<()> {
        let span = 200_000_000 * US_PER_SECOND;
        let values = Column::Float(vec![2.0, 6.0, 9.0]);
        let result = interval_mean(&[0, span / 4, span], &values, span, 0)?;
        assert_eq!(result.values.as_floats(), vec![5.0, 9.0]);
        assert!(interval_mean(&[i64::MIN, 0, i64::MAX], &values, span, 0).is_err());
        Ok(())
    }

    #[test]
    fn interval_scan_switches_to_runs_without_losing_boundary_samples() -> Result<()> {
        let span = EXACT_SECONDS * US_PER_SECOND;
        let times = [
            -1_750_000,
            10_000_000,
            span - 2_000_000,
            span,
            span + 500_001,
            span * 2,
        ];
        let values = [1.0, 3.75, f64::NAN, 9.0, 4.5, 1.0];
        let mut scan = Aggregation::new("interval_mean", times[0], H, 111_111)?;
        for (&time, &value) in times.iter().zip(values.iter()) {
            scan.push(time, Numeric::Float(value), false)?;
        }
        let exact = interval_mean(&times, &Column::Float(values.to_vec()), H, 111_111)?;
        let result = scan.finish()?;
        assert_eq!(result.index, exact.index);
        for (a, b) in result
            .values
            .as_floats()
            .into_iter()
            .zip(exact.values.as_floats())
        {
            assert!(a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan());
        }
        Ok(())
    }

    #[test]
    fn bins_anchor_at_origin() {
        // Data at 00:00 and 01:30, origin 00:00, 1h -> bins 00:00 and 01:00.
        let index = vec![0, 3 * H / 2];
        let r = mean(&index, &Column::Float(vec![1.0, 2.0]), H, 0).ok();
        let r = r.map(|r| (r.index, r.values.as_floats()));
        assert_eq!(r, Some((vec![0, H], vec![1.0, 2.0])));
    }
}
