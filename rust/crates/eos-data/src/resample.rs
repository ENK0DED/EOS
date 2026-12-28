//! The pandas operations of `DataSequence.key_to_series` on a numeric series:
//! `series.resample(freq, origin=origin).first()/.mean()`, the time-weighted
//! `interval_mean`, `interpolate("time")`, `ffill`, `bfill` and `truncate`; and `first()`,
//! `ffill` and `bfill` of a categorical series.
//!
//! Bins follow `_adjust_dates_anchored` of pandas for a `Tick` frequency with
//! `closed="left"` and `label="left"`; `mean` sums with the Kahan compensation of
//! `group_mean`; `interpolate("time")` is `np.interp` over the int64 instants.

use std::sync::Arc;

use eos_pydantic::value::Value;

use crate::error::{DataError, Result};
use crate::series::{Column, Numeric};
use crate::timestamp::floor_div;

/// The most output bins the port computes. A
/// longer result is refused with `NotSupported` (pandas would allocate it).
pub const MAX_BINS: i64 = 2_000_000;

/// The most text in the values of a resampled series or data frame. A text fills every bin up
/// to the next one, so one long text could take all memory.
pub const MAX_TEXT_BYTES: usize = 64 << 20;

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

/// Kahan sum of `group_sum` and `group_mean` for one bin.
#[derive(Default, Clone, Copy)]
struct KahanSum {
    sum: f64,
    compensation: f64,
    count: u64,
}

impl KahanSum {
    fn add(&mut self, value: f64) {
        if value.is_nan() {
            return;
        }
        self.count += 1;
        let y = value - self.compensation;
        let t = self.sum + y;
        self.compensation = t - self.sum - y;
        if self.compensation.is_nan() {
            self.compensation = 0.0;
        }
        self.sum = t;
    }

    fn sum(self) -> f64 {
        if self.count == 0 { f64::NAN } else { self.sum }
    }

    #[allow(clippy::cast_precision_loss)]
    fn mean(self) -> f64 {
        self.sum() / self.count as f64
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

/// The sum of one bin as `np.add.reduceat` gives it: the first value plus the pairwise
/// sum of the others.
fn reduceat_sum(segment: &[f64]) -> f64 {
    segment
        .split_first()
        .map_or(f64::NAN, |(first, rest)| *first + pairwise_sum(rest))
}

/// The mean of one bin: [`reduceat_sum`] divided by the count.
#[allow(clippy::cast_precision_loss)]
fn reduceat_mean(segment: &[f64]) -> f64 {
    reduceat_sum(segment) / segment.len() as f64
}

/// The reductions of the bins of one ordered column. pandas switches *all* bins to
/// compensated summation if even the last value is NaN, so both reductions are kept until
/// the end. Only the current bin needs its values.
struct Reduction {
    mean: bool,
    segment: Vec<f64>,
    reduced: Vec<f64>,
    compensated: Vec<f64>,
    sum: KahanSum,
    any_nan: bool,
}

impl Reduction {
    /// `.mean()`, else `.sum(min_count=1)`.
    fn new(mean: bool) -> Self {
        Self {
            mean,
            segment: Vec::new(),
            reduced: Vec::new(),
            compensated: Vec::new(),
            sum: KahanSum::default(),
            any_nan: false,
        }
    }

    fn close_bin(&mut self) {
        let (reduced, compensated) = if self.mean {
            (reduceat_mean(&self.segment), self.sum.mean())
        } else {
            (reduceat_sum(&self.segment), self.sum.sum())
        };
        self.reduced.push(reduced);
        self.compensated.push(compensated);
        self.segment.clear();
        self.sum = KahanSum::default();
    }

    fn push(&mut self, bin: usize, x: f64) -> Result<()> {
        if bin > self.reduced.len() {
            self.close_bin();
            self.reduced.resize(bin, f64::NAN);
            self.compensated.resize(bin, f64::NAN);
        }
        self.any_nan |= x.is_nan();
        if !self.any_nan {
            if self.segment.len() >= crate::store::MAX_RANGE_BYTES / size_of::<f64>() {
                return Err(crate::store::range_too_large());
            }
            self.segment.push(x);
        }
        self.sum.add(x);
        Ok(())
    }

    fn finish(mut self) -> Vec<f64> {
        self.close_bin();
        if self.any_nan {
            self.compensated
        } else {
            self.reduced
        }
    }
}

// A streaming resample for ordered database scans.
enum Bins {
    First {
        values: Vec<Numeric>,
        all_bool: bool,
        all_int: bool,
    },
    Mean(Reduction),
    /// `interval_mean`: each value holds until the next instant, the last one for a
    /// second. The values are split at the bin edges and weighted by their duration.
    Interval {
        last: Option<(i64, f64)>,
        weighted: Reduction,
        seconds: Reduction,
    },
}

pub(crate) struct Aggregation {
    start: i64,
    freq: i64,
    bins: Bins,
}

/// `held * seconds` and `seconds` of a value that holds for `us` microseconds.
#[allow(clippy::cast_precision_loss)]
fn weigh(
    weighted: &mut Reduction,
    seconds: &mut Reduction,
    bin: usize,
    value: f64,
    us: i64,
) -> Result<()> {
    let duration = if value.is_nan() {
        f64::NAN
    } else {
        us as f64 / 1e6
    };
    weighted.push(bin, value * duration)?;
    seconds.push(bin, duration)
}

impl Aggregation {
    pub(crate) fn new(method: &str, first: i64, freq: i64, origin: i64) -> Result<Self> {
        let bins = match method {
            "first" => Bins::First {
                values: Vec::new(),
                all_bool: true,
                all_int: true,
            },
            "mean" => Bins::Mean(Reduction::new(true)),
            _ => Bins::Interval {
                last: None,
                weighted: Reduction::new(false),
                seconds: Reduction::new(false),
            },
        };
        let (start, _) = bin_edges(first, first, freq, origin)?;
        Ok(Self { start, freq, bins })
    }

    pub(crate) fn push(&mut self, time: i64, value: Numeric, boolean: bool) -> Result<()> {
        if time < self.start {
            return Err(DataError::value("Unordered resampling timestamps"));
        }
        let (_, count) = bin_edges(self.start, time, self.freq, self.start)?;
        let bin = usize::try_from(count - 1).unwrap_or(0);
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
            Bins::Mean(means) => means.push(bin, value.as_float())?,
            Bins::Interval {
                last,
                weighted,
                seconds,
            } => {
                if let Some((mut from, held)) = last.replace((time, value.as_float())) {
                    while from < time {
                        let bin = bin_of(from, self.start, self.freq);
                        let edge = self.start + (bin as i64 + 1).saturating_mul(self.freq);
                        let until = time.min(edge);
                        weigh(weighted, seconds, bin, held, until - from)?;
                        from = until;
                    }
                }
            }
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
            Bins::Mean(means) => Column::Float(means.finish()),
            Bins::Interval {
                last,
                mut weighted,
                mut seconds,
            } => {
                if let Some((time, held)) = last {
                    let bin = bin_of(time, self.start, self.freq);
                    weigh(&mut weighted, &mut seconds, bin, held, 1_000_000)?;
                }
                Column::Float(
                    weighted
                        .finish()
                        .into_iter()
                        .zip(seconds.finish())
                        .map(|(value, seconds)| value / seconds)
                        .collect(),
                )
            }
        };
        Ok(Resampled {
            index: labels(self.start, values.len() as i64, self.freq),
            values,
        })
    }
}

/// `series.resample(freq, origin=origin).first()` of a series that is not numeric: the
/// first value of each bin, `None` without one.
pub(crate) struct Categories {
    start: i64,
    freq: i64,
    // The first value of each bin that has one, and which of them each bin shows.
    values: Vec<Value>,
    bins: Vec<Option<usize>>,
    text: bool,
}

impl Categories {
    pub(crate) fn new(first: i64, freq: i64, origin: i64) -> Result<Self> {
        let (start, _) = bin_edges(first, first, freq, origin)?;
        Ok(Self {
            start,
            freq,
            values: Vec::new(),
            bins: Vec::new(),
            text: true,
        })
    }

    /// A value repeated before or after the samples. pandas joins it as a series of its own:
    /// a missing one makes a series of text one of objects.
    pub(crate) fn repeat(&mut self, time: i64, value: &Value) -> Result<()> {
        self.text &= !crate::sequence::is_na(value);
        self.push(time, value)
    }

    pub(crate) fn push(&mut self, time: i64, value: &Value) -> Result<()> {
        if time < self.start {
            return Err(DataError::value("Unordered resampling timestamps"));
        }
        let (_, count) = bin_edges(self.start, time, self.freq, self.start)?;
        let bin = usize::try_from(count - 1).unwrap_or(0);
        self.bins.resize(bin + 1, None);
        self.text &= matches!(value, Value::Str(_)) || crate::sequence::is_na(value);
        if self.bins[bin].is_none() && !crate::sequence::is_na(value) {
            self.bins[bin] = Some(self.values.len());
            self.values.push(value.clone());
        }
        Ok(())
    }

    /// The bins from `before` to `after` with the values after `fill_method`: there is nothing
    /// between two categories, so interpolation keeps the last one.
    ///
    /// # Errors
    ///
    /// `NotSupported` beyond [`MAX_TEXT_BYTES`] of text that the bins cannot share.
    pub(crate) fn finish(
        mut self,
        fill_method: Option<&str>,
        before: Option<i64>,
        after: Option<i64>,
    ) -> Result<Resampled> {
        let fill = |bins: &mut dyn Iterator<Item = &mut Option<usize>>| {
            let mut last = None;
            for bin in bins {
                last = bin.or(last);
                *bin = last;
            }
        };
        match fill_method {
            Some("none") => {}
            Some("bfill") => fill(&mut self.bins.iter_mut().rev()),
            _ => fill(&mut self.bins.iter_mut()),
        }
        let mut index = labels(self.start, self.bins.len() as i64, self.freq);
        let lo = before.map_or(0, |b| index.partition_point(|t| *t < b));
        let hi = after.map_or(index.len(), |a| index.partition_point(|t| *t <= a));
        let shown = self.bins.get(lo..hi).unwrap_or_default();
        index = index.get(lo..hi).unwrap_or_default().to_vec();
        let values = if self.text {
            let texts: Vec<Option<Arc<str>>> = self
                .values
                .iter()
                .map(|value| value.as_str_like().map(Arc::from))
                .collect();
            let shared = |bin: &Option<usize>| bin.and_then(|value| texts.get(value)?.clone());
            Column::Str(shown.iter().map(shared).collect())
        } else {
            // Every bin owns its text here, however few texts there are.
            let bytes = shown.iter().flatten().fold(0usize, |bytes, value| {
                bytes.saturating_add(self.values.get(*value).map_or(0, text_bytes))
            });
            check_text_bytes(bytes)?;
            let object = |bin: &Option<usize>| bin.and_then(|value| self.values.get(value));
            let objects = shown.iter().map(object);
            Column::Object(objects.map(|v| v.cloned().unwrap_or(Value::None)).collect())
        };
        Ok(Resampled { index, values })
    }
}

/// The bytes of the text a value holds.
pub(crate) fn text_bytes(value: &Value) -> usize {
    crate::sequence::value_bytes(value) - size_of::<Value>()
}

/// Checks the text of a resampled answer.
///
/// # Errors
///
/// `NotSupported` beyond [`MAX_TEXT_BYTES`].
pub(crate) fn check_text_bytes(bytes: usize) -> Result<()> {
    if bytes > MAX_TEXT_BYTES {
        return Err(DataError::not_supported(format!(
            "a resampled series with {bytes} bytes of text (the port returns at most \
             {MAX_TEXT_BYTES}); request a shorter range or a longer interval"
        )));
    }
    Ok(())
}

/// The means of the bins of sorted values: `np.add.reduceat` per bin when no value is NaN
/// (`_reduceat_aggregate` of pandas), else the Kahan sums of `group_mean` skipping NaN.
fn bin_means(bins: &[usize], values: &[f64], n: usize) -> Vec<f64> {
    let any_nan = values.iter().any(|v| v.is_nan());
    if any_nan {
        let mut sums = vec![KahanSum::default(); n];
        for (b, v) in bins.iter().zip(values) {
            if let Some(sum) = sums.get_mut(*b) {
                sum.add(*v);
            }
        }
        return sums.into_iter().map(KahanSum::mean).collect();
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

/// `interval_mean` of a numeric series: the mean over the time of each bin, each value
/// holding until the next instant and the last one for a second.
///
/// # Errors
///
/// `NotSupported` for a span outside i64 microseconds or beyond [`MAX_BINS`] output bins.
pub fn interval_mean(index: &[i64], values: &Column, freq: i64, origin: i64) -> Result<Resampled> {
    if index.len() != values.len() {
        return Err(DataError::value("Series index and value lengths differ"));
    }
    let Some(&first) = index.first() else {
        return Ok(Resampled {
            index: Vec::new(),
            values: Column::Float(Vec::new()),
        });
    };
    let mut aggregation = Aggregation::new("interval_mean", first, freq, origin)?;
    for (&time, value) in index.iter().zip(values.as_floats()) {
        aggregation.push(time, Numeric::Float(value), false)?;
    }
    aggregation.finish()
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
    fn interval_mean_weighs_by_duration() -> Result<()> {
        // 1 for a quarter, NaN for a quarter, 4 for half an hour; then 4 for its second.
        let values = Column::Float(vec![1.0, f64::NAN, 4.0]);
        let result = interval_mean(&[0, H / 4, H / 2], &values, H / 2, 0)?;
        assert_eq!(result.index, vec![0, H / 2]);
        assert_eq!(result.values.as_floats(), vec![1.0, 4.0]);
        // A long history costs its samples and bins, not its seconds.
        let span = 200_000_000_000_000;
        let values = Column::Float(vec![2.0, 6.0, 9.0]);
        let result = interval_mean(&[0, span / 4, span], &values, span, 0)?;
        assert_eq!(result.values.as_floats(), vec![5.0, 9.0]);
        assert!(interval_mean(&[i64::MIN, 0, i64::MAX], &values, span, 0).is_err());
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
