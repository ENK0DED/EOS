//! Periodic full charge of a stationary battery.
//!
//! Port of `akkudoktoreos/optimization/fullcharge.py`. LFP batteries can only recalibrate
//! their state of charge close to full charge, so many battery management systems expect
//! a full charge every few weeks. The last full charge is read from the measured state of
//! charge or, if the battery reports it, from an external completion counter; nothing is
//! stored.
//!
//! The samples are `(time, value)` pairs of any value ([`SampleValue`]): the reference
//! filters them by their Python type. The functions return the exceptions of the date-time
//! arithmetic ([`PyError`]).

use std::cmp::Ordering;

use eos_time::datetime::{DateTime, Units};
use eos_time::error::PyError;
use eos_time::timedelta::{Num, TimeDelta};

use crate::datetimes;

/// A due full charge never has to be finished in less time than this, so the optimizer can
/// still pick a cheap slot even when the deadline is close or already overdue \[h\].
///
/// `fullcharge.py:FULL_CHARGE_MIN_LEAD_HOURS`.
pub const FULL_CHARGE_MIN_LEAD_HOURS: i64 = 24;

/// The value of a sample as the reference sees its Python type.
///
/// `isinstance(value, (int, float))` takes a `bool` (an int) and a float (`np.float64` is
/// one); everything else (`None`, a string, a list, ...) is no number.
#[derive(Debug, Clone, PartialEq)]
pub enum SampleValue {
    /// `None`.
    None,
    /// A `bool`.
    Bool(bool),
    /// An `int` (of 64 bits).
    Int(i64),
    /// A `float`.
    Float(f64),
    /// Any other value: a string, a list, ...
    Other,
}

/// A sample: the time and the value.
pub type Sample = (DateTime, SampleValue);

/// The result of a function of this module: the exceptions of the date-time arithmetic.
pub type Result<T> = std::result::Result<T, PyError>;

/// `int < float`, `int >= float`, ... of Python: the exact comparison, `None` for NaN.
fn cmp_int_float(int: i128, float: f64) -> Option<Ordering> {
    // 2^127: every i128 lies below, every float from here on above.
    const LIMIT: f64 = 170_141_183_460_469_231_731_687_303_715_884_105_728.0;
    if float.is_nan() {
        return None;
    }
    if float >= LIMIT {
        return Some(Ordering::Less);
    }
    if float < -LIMIT {
        return Some(Ordering::Greater);
    }
    let whole = float.trunc();
    // Exact: an integral float of less than 2^127 in magnitude.
    #[allow(clippy::cast_possible_truncation)]
    let whole_int = whole as i128;
    Some(int.cmp(&whole_int).then_with(|| {
        let fraction = float - whole;
        if fraction > 0.0 {
            Ordering::Less
        } else if fraction < 0.0 {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }))
}

/// `value * 100 >= detect_percentage - 1e-9` of a number sample: an int product (a bool is
/// 0 or 1) compares exactly with the float.
fn counts_as_full(value: &SampleValue, threshold: f64) -> bool {
    let int = match value {
        SampleValue::Float(v) => return v * 100.0 >= threshold,
        SampleValue::Int(v) => i128::from(*v),
        SampleValue::Bool(b) => i128::from(*b),
        SampleValue::None | SampleValue::Other => return false,
    };
    cmp_int_float(int * 100, threshold).is_some_and(|o| o != Ordering::Less)
}

/// `value is not None and isinstance(value, (int, float)) and math.isfinite(value)`.
fn finite_number(value: &SampleValue) -> bool {
    match value {
        SampleValue::Float(v) => v.is_finite(),
        // `math.isfinite` of an int converts it to a float: finite for 64 bits.
        SampleValue::Int(_) | SampleValue::Bool(_) => true,
        SampleValue::None | SampleValue::Other => false,
    }
}

/// `timedelta(days=interval_days)`.
fn interval(interval_days: Num) -> Result<TimeDelta> {
    let z = Num::ZERO;
    TimeDelta::new(interval_days, z, z, z, z, z, z)
}

/// `max(dates, key=timestamp)` (`largest`) or `min(...)` of a list that is not empty: the
/// first of equal keys.
fn extreme<'a>(dates: &[&'a DateTime], largest: bool) -> Result<&'a DateTime> {
    let mut best = dates[0];
    let mut best_key = best.timestamp()?;
    for date in &dates[1..] {
        let key = date.timestamp()?;
        if (largest && key > best_key) || (!largest && key < best_key) {
            best = date;
            best_key = key;
        }
    }
    Ok(best)
}

/// Returns the moment by which the next full charge is due.
///
/// Port of `fullcharge.py:full_charge_deadline`.
///
/// - `samples`: measured state of charge as (time, factor 0.0 ... 1.0) pairs. Samples
///   after `now` and values that are no finite number are ignored; a bool counts.
/// - `interval_days`: maximum number of days between two full charges.
/// - `detect_percentage`: state of charge from which a sample counts as full \[%\].
///
/// Returns `None` without a valid sample. Without a full sample the interval counts from
/// the oldest one; of equal times the first sample counts.
///
/// # Errors
///
/// The errors of `timedelta(days=interval_days)` (raised before the samples are read),
/// of `timestamp()` and of the addition.
pub fn full_charge_deadline(
    samples: &[Sample],
    now: &DateTime,
    interval_days: Num,
    detect_percentage: Num,
) -> Result<Option<DateTime>> {
    let interval = interval(interval_days)?;
    let mut valid: Vec<&Sample> = Vec::new();
    for sample in samples {
        // `date.timestamp() <= now.timestamp()` is evaluated last, and `now` each time.
        if finite_number(&sample.1) && sample.0.timestamp()? <= now.timestamp()? {
            valid.push(sample);
        }
    }
    if valid.is_empty() {
        return Ok(None);
    }
    let threshold = detect_percentage.as_f64() - 1e-9;
    let full: Vec<&DateTime> = valid
        .iter()
        .filter(|(_, value)| counts_as_full(value, threshold))
        .map(|(date, _)| date)
        .collect();
    let reference = if full.is_empty() {
        let all: Vec<&DateTime> = valid.iter().map(|(date, _)| date).collect();
        extreme(&all, false)?
    } else {
        extreme(&full, true)?
    };
    Ok(Some(datetimes::plus_timedelta(reference, interval)?))
}

/// Returns the finite numeric samples up to `now`, oldest first.
///
/// Port of `fullcharge.py:_valid_samples`: a bool is no sample here, an int becomes a float
/// (`float()`, to the nearest), and the sort is stable by `timestamp()`.
///
/// # Errors
///
/// The errors of `timestamp()`.
pub fn valid_samples(samples: &[Sample], now: &DateTime) -> Result<Vec<(DateTime, f64)>> {
    let mut valid: Vec<(f64, DateTime, f64)> = Vec::new();
    for (date, value) in samples {
        #[allow(clippy::cast_precision_loss)]
        let number = match value {
            SampleValue::Float(v) if v.is_finite() => *v,
            SampleValue::Int(v) => *v as f64,
            _ => continue,
        };
        if date.timestamp()? <= now.timestamp()? {
            valid.push((0.0, date.clone(), number));
        }
    }
    for entry in &mut valid {
        entry.0 = entry.1.timestamp()?;
    }
    // A stable sort by `<` of the keys; a timestamp is never NaN.
    valid.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    Ok(valid
        .into_iter()
        .map(|(_, date, value)| (date, value))
        .collect())
}

/// Returns the next full charge deadline from an external completion counter.
///
/// Port of `fullcharge.py:completion_counter_deadline`. The last full charge is the first
/// reading after the last increase (`value > previous`); a counter that goes down is no
/// full charge. Without an increase the interval counts from the oldest reading; `None`
/// without a valid reading.
///
/// # Errors
///
/// The errors of [`valid_samples`], then of `timedelta(days=interval_days)` and of the
/// addition.
pub fn completion_counter_deadline(
    samples: &[Sample],
    now: &DateTime,
    interval_days: Num,
) -> Result<Option<DateTime>> {
    let valid = valid_samples(samples, now)?;
    if valid.is_empty() {
        return Ok(None);
    }
    let mut reference = &valid[0].0;
    for pair in valid.windows(2) {
        if pair[1].1 > pair[0].1 {
            reference = &pair[1].0;
        }
    }
    Ok(Some(datetimes::plus_timedelta(
        reference,
        interval(interval_days)?,
    )?))
}

/// Returns when the battery last reached the full charge threshold and stayed there.
///
/// Port of `fullcharge.py:full_charge_hold_start`: the time of the oldest sample of the
/// uninterrupted run of full samples (`value * 100 >= detect_percentage - 1e-9`) that ends
/// with the latest one, `None` if the latest sample is not full.
///
/// # Errors
///
/// The errors of [`valid_samples`].
pub fn full_charge_hold_start(
    samples: &[Sample],
    now: &DateTime,
    detect_percentage: Num,
) -> Result<Option<DateTime>> {
    let mut start = None;
    for (date, value) in valid_samples(samples, now)?.into_iter().rev() {
        if value * 100.0 < detect_percentage.as_f64() - 1e-9 {
            break;
        }
        start = Some(date);
    }
    Ok(start)
}

/// Returns the deadline handed to the optimizer, at least the minimum lead time from now.
///
/// Port of `fullcharge.py:enforced_full_charge_deadline`: `deadline`, or
/// [`FULL_CHARGE_MIN_LEAD_HOURS`] after `now` if that is later.
///
/// # Errors
///
/// `AttributeError` for a `now` of the standard library (it has no `add`), the errors of
/// the addition and of `timestamp()`.
pub fn enforced_full_charge_deadline(deadline: &DateTime, now: &DateTime) -> Result<DateTime> {
    let earliest = datetimes::add(
        now,
        &Units {
            hours: Num::Int(FULL_CHARGE_MIN_LEAD_HOURS),
            ..Units::default()
        },
    )?;
    if deadline.timestamp()? < earliest.timestamp()? {
        return Ok(earliest);
    }
    Ok(deadline.clone())
}
