//! `measurement/energy.py`: quality-aware energy conversion of raw measurement samples.
//!
//! No extrapolation beyond the last sample. Intervals use elapsed UTC seconds.
//!
//! The arguments are typed as the callers pass them (`measurement/measurement.py`,
//! `prediction/pvakkuadapt.py`, `server/eos.py`): a raw reading is any stored object
//! ([`Value`]), the quality is a dict keyed by POSIX seconds, the channel is the fields of
//! a `MeasurementChannelSettings`, ints are Python ints of any size ([`Int`]). What a typed
//! caller cannot pass is listed in `rust/PORTING.md` (section of `eos-measurement`).

use std::collections::{HashMap, HashSet};

use eos_numeric::py;
use eos_pydantic::value::{EnumKind, Int, Value, int_of_whole_float};
use eos_thermal::quality::{SampleQuality, SampleStatus};
use eos_time::datetime::{DateTime, DtClass, utc_from_timestamp};
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use eos_time::timedelta::Num;
use eos_time::tz;

use crate::error::{Error, Result};

/// `MeasurementChannelSettings.quantity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantity {
    /// `"power"`.
    Power,
    /// `"cumulative_energy"`.
    CumulativeEnergy,
    /// `"interval_energy"`.
    IntervalEnergy,
    /// `"temperature"`.
    Temperature,
    /// `"presence"`.
    Presence,
}

/// `MeasurementChannelSettings.unit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// `"W"`.
    W,
    /// `"kW"`.
    KW,
    /// `"Wh"`.
    Wh,
    /// `"kWh"`.
    KWh,
    /// `"degC"`.
    DegC,
    /// `"1"`.
    One,
}

/// `MeasurementChannelSettings.integration_method`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationMethod {
    /// `"hold"`.
    Hold,
    /// `"linear"`.
    Linear,
}

/// `MeasurementChannelSettings.timestamp_reference`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampReference {
    /// `"start"`.
    Start,
    /// `"end"`.
    End,
}

/// The fields of a `MeasurementChannelSettings` (`measurement/measurement.py`) that the
/// conversion reads.
///
/// The conversion does not validate the channel: it reads the fields as they are, also
/// combinations the model validator refuses (`model_construct`), and so does the port.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasurementChannelSettings {
    /// `quantity`.
    pub quantity: Quantity,
    /// `unit`.
    pub unit: Unit,
    /// `integration_method`.
    pub integration_method: Option<IntegrationMethod>,
    /// `max_gap_seconds`.
    pub max_gap_seconds: Option<Int>,
    /// `interval_seconds`.
    pub interval_seconds: Option<Int>,
    /// `timestamp_reference`.
    pub timestamp_reference: Option<TimestampReference>,
}

/// `EnergyInterval.coverage_status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageStatus {
    /// `"complete"`.
    Complete,
    /// `"partial"`.
    Partial,
    /// `"missing"`.
    Missing,
    /// `"invalid"`.
    Invalid,
}

impl CoverageStatus {
    /// The Python value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Missing => "missing",
            Self::Invalid => "invalid",
        }
    }
}

/// `EnergyInterval`: energy and actual temporal support; missing energy is never
/// zero-filled.
#[derive(Debug, Clone)]
pub struct EnergyInterval {
    /// `start`: a `datetime.datetime` in `datetime.timezone.utc`.
    pub start: DateTime,
    /// `end`.
    pub end: DateTime,
    /// `energy_wh`.
    pub energy_wh: Option<f64>,
    /// `observed_energy_wh`.
    pub observed_energy_wh: Option<f64>,
    /// `coverage_seconds`.
    pub coverage_seconds: f64,
    /// `coverage_status`.
    pub coverage_status: CoverageStatus,
    /// `methods`, sorted.
    pub methods: Vec<&'static str>,
    /// `flags`, sorted.
    pub flags: Vec<&'static str>,
    /// `coverage_ranges`.
    pub coverage_ranges: Vec<(DateTime, DateTime)>,
}

/// `float(value)` of a Python int.
fn int_to_float(value: &Int) -> Result<f64> {
    value.to_f64().ok_or_else(Error::int_too_large)
}

/// `x > n` of a float and an int: Python compares exactly (`float_richcompare`).
fn float_gt_int(x: f64, n: &Int) -> bool {
    if x.is_nan() {
        return false;
    }
    if x.is_infinite() {
        return x > 0.0;
    }
    // For an int `n`, `x > n` holds exactly when `ceil(x) > n`.
    int_of_whole_float(x.ceil()) > *n
}

/// `n <= 0` of a Python int.
fn int_not_positive(n: &Int) -> bool {
    *n <= Int::Small(0)
}

/// `_timestamp`: POSIX seconds of an aware date-time.
///
/// # Errors
///
/// `ValueError("Explicit timezone required.")` for a naive value.
fn timestamp(value: &DateTime) -> Result<f64> {
    if value.tz.is_none() || value.utcoffset()?.is_none() {
        return Err(Error::value("Explicit timezone required."));
    }
    Ok(value.timestamp()?)
}

/// `_date`: `datetime.fromtimestamp(value, timezone.utc)`, rounded to microseconds with
/// halves to even.
fn date(value: f64) -> Result<DateTime> {
    Ok(DateTime::new(
        utc_from_timestamp(Num::Float(value))?,
        0,
        Some(tz::std_utc()),
        DtClass::Stdlib,
    ))
}

/// `measurement/energy.py:valid_reading`: the value of a raw reading that counts as a
/// valid observation.
///
/// A reading counts when it is a finite number (not a bool) whose sample quality is
/// neither invalid nor unavailable. An int (also an `IntEnum` member) counts with its
/// nearest float.
///
/// # Errors
///
/// `OverflowError("int too large to convert to float")` for an int beyond the floats
/// (`math.isfinite` converts it), whatever the quality.
pub fn valid_reading(value: &Value, quality: Option<&SampleQuality>) -> Result<Option<f64>> {
    let number = match value {
        Value::Int(int) => int_to_float(int)?,
        Value::Float(x) if x.is_finite() => *x,
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::IntEnum | EnumKind::IntMixin) =>
        {
            match member.value() {
                Value::Int(int) => int_to_float(int)?,
                Value::Bool(flag) => f64::from(u8::from(*flag)),
                _ => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    if let Some(quality) = quality
        && matches!(
            quality.status,
            SampleStatus::Invalid | SampleStatus::Unavailable
        )
    {
        return Ok(None);
    }
    Ok(Some(number))
}

/// `hour_start + one_hour` with `one_hour = to_duration("1 hour")`: pendulum's
/// `__add__` (one elapsed hour) for a pendulum or pydantic `DateTime`, the standard
/// library's `datetime + timedelta` (the wall clock, fold 0) for a `datetime.datetime`.
fn plus_one_hour(
    hour_start: &DateTime,
    one_hour: &eos_time::duration::Duration,
) -> Result<DateTime> {
    Ok(match hour_start.class {
        DtClass::Stdlib => hour_start.add_td(&one_hour.td)?,
        DtClass::Pendulum | DtClass::Pydantic => hour_start.plus_duration(one_hour)?,
    })
}

/// `x < n` of a float and an int, compared exactly.
fn float_lt_int(x: f64, n: &Int) -> bool {
    if x.is_nan() {
        return false;
    }
    if x.is_infinite() {
        return x < 0.0;
    }
    // For an int `n`, `x < n` holds exactly when `floor(x) < n`.
    int_of_whole_float(x.floor()) < *n
}

/// `measurement/energy.py:overlapping_readings`: the readings of an interval energy
/// channel whose source interval overlaps another, ascending.
///
/// `timestamps` are the times of the stored readings in seconds since the epoch, sorted
/// ascending. All source intervals of a channel have the same duration, so a reading
/// overlaps another one exactly when one of its neighbours in time is less than that
/// duration away. Both readings of such a pair are returned: which of them holds the right
/// total is unknown. Empty for other quantities.
#[must_use]
pub fn overlapping_readings(timestamps: &[f64], channel: &MeasurementChannelSettings) -> Vec<f64> {
    let (Quantity::IntervalEnergy, Some(duration)) = (channel.quantity, &channel.interval_seconds)
    else {
        return Vec::new();
    };
    let mut overlapping: Vec<f64> = Vec::new();
    for pair in timestamps.windows(2) {
        if float_lt_int(pair[1] - pair[0], duration) {
            overlapping.extend(pair);
        }
    }
    // A reading between two others is there twice in a row.
    overlapping.dedup();
    overlapping
}

/// `measurement/energy.py:hourly_energy_to_meter_readings`: cumulative meter readings
/// for energy values of whole hours.
///
/// The hours are keyed by their instant (`timestamp()`, local time for a naive value):
/// an hour given twice keeps the place of its first occurrence and its last date and
/// energy, then the instants are sorted. The first hour gets the start reading 0.0 at its
/// own time, every hour the running sum at `time + 1 hour`.
///
/// # Errors
///
/// What `timestamp()` and the addition of the hour raise (`OverflowError("date value
/// out of range")` after 9999-12-31 23:00).
pub fn hourly_energy_to_meter_readings(
    hourly_energy_kwh: &[(DateTime, f64)],
) -> Result<(Vec<DateTime>, Vec<f64>)> {
    // `hours: dict[float, tuple[DateTime, float]]`: the instants in insertion order with
    // the index of the last pair given for each.
    let mut instants: Vec<(f64, usize)> = Vec::new();
    let mut slots: HashMap<u64, usize> = HashMap::new();
    for (index, (hour_start, _)) in hourly_energy_kwh.iter().enumerate() {
        let instant = hour_start.timestamp()?;
        // `0.0 == -0.0` in a dict; a timestamp is never NaN.
        let key = if instant == 0.0 { 0 } else { instant.to_bits() };
        match slots.get(&key) {
            Some(&slot) => instants[slot].1 = index,
            None => {
                slots.insert(key, instants.len());
                instants.push((instant, index));
            }
        }
    }
    let one_hour = match to_duration(&Input::Str("1 hour".into()), &Input::None)? {
        Formatted::Value(duration) => duration,
        Formatted::Text(_) => {
            return Err(Error::value("to_duration returned text without as_string"));
        }
    };
    // `sorted(hours)`: a stable sort of distinct floats without NaN.
    instants.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut reading_dates = Vec::with_capacity(instants.len() + 1);
    let mut reading_values = Vec::with_capacity(instants.len() + 1);
    let mut reading_kwh = 0.0;
    for (position, &(_, index)) in instants.iter().enumerate() {
        let (hour_start, energy) = &hourly_energy_kwh[index];
        if position == 0 {
            reading_dates.push(hour_start.clone());
            reading_values.push(0.0);
        }
        reading_kwh += energy;
        reading_dates.push(plus_one_hour(hour_start, &one_hour)?);
        reading_values.push(reading_kwh);
    }
    Ok((reading_dates, reading_values))
}

/// The quality dict of `energy_intervals`: `quality.get(time, SampleQuality())`.
struct QualityLookup<'a> {
    entries: &'a [(f64, SampleQuality)],
    index: HashMap<u64, usize>,
    default: SampleQuality,
}

impl<'a> QualityLookup<'a> {
    /// The dict of the entries, the last of equal keys winning as in `dict(pairs)`.
    fn new(entries: &'a [(f64, SampleQuality)]) -> Self {
        let mut index = HashMap::new();
        for (position, (key, _)) in entries.iter().enumerate() {
            // A NaN key is never found by a lookup with another float object.
            if !key.is_nan() {
                index.insert(key_bits(*key), position);
            }
        }
        Self {
            entries,
            index,
            default: SampleQuality::default(),
        }
    }

    fn get(&self, time: f64) -> &SampleQuality {
        if time.is_nan() {
            return &self.default;
        }
        match self.index.get(&key_bits(time)) {
            Some(&position) => &self.entries[position].1,
            None => &self.default,
        }
    }
}

/// The bits of a float key, `-0.0` as `0.0` (they are one key of a dict).
fn key_bits(key: f64) -> u64 {
    if key == 0.0 { 0 } else { key.to_bits() }
}

/// `OVERLAPPING_SAMPLES`: the flag of slots touched by interval energy readings whose
/// source intervals overlap.
pub const OVERLAPPING_SAMPLES: &str = "overlapping_samples";

/// `_EnergySegment`: start, end, start and end power in W, method, flags that exclude the
/// energy of the segment.
struct Segment {
    a: f64,
    b: f64,
    pa: Option<f64>,
    pb: Option<f64>,
    method: &'static str,
    flags: [Option<&'static str>; 2],
}

/// `SampleQuality.status` as text.
fn status_str(status: SampleStatus) -> &'static str {
    match status {
        SampleStatus::Measured => "measured",
        SampleStatus::Estimated => "estimated",
        SampleStatus::Invalid => "invalid",
        SampleStatus::Unavailable => "unavailable",
    }
}

/// Adds a text to a Python set kept as a list.
fn add(set: &mut Vec<&'static str>, item: &'static str) {
    if !set.contains(&item) {
        set.push(item);
    }
}

/// `measurement/energy.py:energy_intervals`: converts finite samples, preserving gaps,
/// resets and partial coverage.
///
/// Hold applies only between consecutive observations within `max_gap_seconds`.
/// Null and invalid observations break continuity. Meter resets invalidate that segment.
/// Fixed interval energy is uniformly allocated when a target cuts its source interval.
/// Interval energy readings whose source intervals overlap contribute neither energy nor
/// coverage; the slots they touch carry the flag [`OVERLAPPING_SAMPLES`]. `overlapping`
/// holds the times of readings the caller found to overlap, for example with readings
/// outside `samples`. Overlaps among `samples` are found here as well.
///
/// # Errors
///
/// The `ValueError`s of the reference in its order (channel quantity, a naive `start`,
/// `end` or sample time, the range and the interval, duplicate times, a missing interval
/// duration), `OverflowError` for an int beyond the floats
/// where the reference converts it, `ZeroDivisionError` for an interval duration of 0
/// (only an unvalidated channel holds one).
pub fn energy_intervals(
    samples: &[(DateTime, Value)],
    channel: &MeasurementChannelSettings,
    start: &DateTime,
    end: &DateTime,
    interval_seconds: &Int,
    quality: Option<&[(f64, SampleQuality)]>,
    overlapping: &[f64],
) -> Result<Vec<EnergyInterval>> {
    if !matches!(
        channel.quantity,
        Quantity::Power | Quantity::CumulativeEnergy | Quantity::IntervalEnergy
    ) {
        return Err(Error::value(
            "Energy conversion requires a power or energy channel.",
        ));
    }
    let left = timestamp(start)?;
    let right = timestamp(end)?;
    if right <= left || int_not_positive(interval_seconds) {
        return Err(Error::value(
            "Require end > start and positive integer interval_seconds.",
        ));
    }
    let mut points = samples
        .iter()
        .map(|(time, value)| Ok((timestamp(time)?, value)))
        .collect::<Result<Vec<_>>>()?;
    // `sorted(..., key=point[0])`: stable; timestamps are never NaN.
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if points.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(Error::value(
            "Duplicate sample timestamps must be resolved before conversion.",
        ));
    }
    let scale = if matches!(channel.unit, Unit::KW | Unit::KWh) {
        1000.0
    } else {
        1.0
    };
    let quality = QualityLookup::new(quality.unwrap_or(&[]));
    let number = |value: &Value, sample: &SampleQuality| -> Result<Option<f64>> {
        Ok(valid_reading(value, Some(sample))?.map(|reading| reading * scale))
    };
    let cumulative = channel.quantity == Quantity::CumulativeEnergy;
    let linear = channel.integration_method == Some(IntegrationMethod::Linear);

    let mut segments: Vec<Segment> = Vec::new();
    if channel.quantity == Quantity::IntervalEnergy {
        let Some(duration) = &channel.interval_seconds else {
            return Err(Error::value("Interval duration is required."));
        };
        let times: Vec<f64> = points.iter().map(|(time, _)| *time).collect();
        let excluded: HashSet<u64> = overlapping_readings(&times, channel)
            .iter()
            .chain(overlapping)
            .map(|time| key_bits(*time))
            .collect();
        for &(time, raw) in &points {
            let a = if channel.timestamp_reference == Some(TimestampReference::Start) {
                time
            } else {
                time - int_to_float(duration)?
            };
            let b = a + int_to_float(duration)?;
            let value = number(raw, quality.get(time))?;
            let power = match value {
                Some(value) => Some(py::true_div(value * 3600.0, int_to_float(duration)?)?),
                None => None,
            };
            segments.push(Segment {
                a,
                b,
                pa: power,
                pb: power,
                method: "interval_energy",
                flags: [
                    power.is_none().then_some("invalid_sample"),
                    excluded
                        .contains(&key_bits(time))
                        .then_some(OVERLAPPING_SAMPLES),
                ],
            });
        }
    } else {
        for pair in points.windows(2) {
            let ((a, raw_a), (b, raw_b)) = (pair[0], pair[1]);
            let (qa, qb) = (quality.get(a), quality.get(b));
            let (va, vb) = (number(raw_a, qa)?, number(raw_b, qb)?);
            let mut flag = None;
            if channel
                .max_gap_seconds
                .as_ref()
                .is_some_and(|gap| float_gt_int(b - a, gap))
            {
                flag = Some("gap_too_large");
            } else if va.is_none() || (vb.is_none() && (cumulative || linear)) {
                flag = Some("invalid_sample");
            }
            let (method, pa, pb);
            if cumulative {
                method = "meter_difference";
                if let (Some(va), Some(vb)) = (va, vb)
                    && vb < va
                {
                    flag = Some("meter_reset");
                }
                if qb.reset || qa.generation != qb.generation {
                    flag = Some("meter_reset");
                }
                let power = match (flag, va, vb) {
                    (None, Some(va), Some(vb)) => Some((vb - va) * 3600.0 / (b - a)),
                    _ => None,
                };
                pa = power;
                pb = power;
            } else {
                method = "integrated_power";
                pa = va;
                pb = if linear { vb } else { va };
            }
            segments.push(Segment {
                a,
                b,
                pa,
                pb,
                method,
                flags: [flag, None],
            });
        }
    }

    let end_reference = channel.quantity == Quantity::IntervalEnergy
        && channel.timestamp_reference == Some(TimestampReference::End);
    let mut result = Vec::new();
    let mut slot = left;
    let mut segment_index = 0;
    while slot < right {
        // `slot + interval_seconds` converts the int in every iteration.
        let stop = py::min(slot + int_to_float(interval_seconds)?, right);
        let mut total = 0.0;
        let mut coverage = 0.0;
        let mut methods: Vec<&'static str> = Vec::new();
        let mut flags: Vec<&'static str> = Vec::new();
        let mut ranges: Vec<(DateTime, DateTime)> = Vec::new();
        while segment_index < segments.len() && segments[segment_index].b <= slot {
            segment_index += 1;
        }
        for segment in &segments[segment_index..] {
            let Segment {
                a,
                b,
                pa,
                pb,
                method,
                flags: excluding,
            } = *segment;
            if a >= stop {
                break;
            }
            let (lo, hi) = (py::max(a, slot), py::min(b, stop));
            if hi <= lo {
                continue;
            }
            // Quality follows the endpoints used by the integration rule.
            let source_time = if end_reference { b } else { a };
            let mut statuses = vec![status_str(quality.get(source_time).status)];
            if cumulative || linear {
                let status = status_str(quality.get(b).status);
                if !statuses.contains(&status) {
                    statuses.push(status);
                }
            }
            for status in statuses {
                if status != "measured" {
                    add(&mut flags, status);
                }
            }
            if excluding != [None, None] {
                for flag in excluding.into_iter().flatten() {
                    add(&mut flags, flag);
                }
                continue;
            }
            let (Some(pa), Some(pb)) = (pa, pb) else {
                return Err(Error::value(
                    "Valid segment requires finite endpoint powers.",
                ));
            };
            let p_lo = pa + py::true_div((pb - pa) * (lo - a), b - a)?;
            let p_hi = pa + py::true_div((pb - pa) * (hi - a), b - a)?;
            total += (p_lo + p_hi) / 2.0 * (hi - lo) / 3600.0;
            coverage += hi - lo;
            let lo_date = date(lo)?;
            match ranges.last_mut() {
                Some(last) if last.1.eq(&lo_date)? => last.1 = date(hi)?,
                _ => ranges.push((lo_date, date(hi)?)),
            }
            add(&mut methods, method);
            if (method == "meter_difference" || method == "interval_energy") && (lo != a || hi != b)
            {
                add(&mut methods, "allocated_energy");
            }
        }
        let complete = (coverage - (stop - slot)).abs() < 1e-6;
        let status = if complete {
            CoverageStatus::Complete
        } else if coverage != 0.0 {
            CoverageStatus::Partial
        } else if !flags.is_empty() {
            CoverageStatus::Invalid
        } else {
            CoverageStatus::Missing
        };
        methods.sort_unstable();
        flags.sort_unstable();
        result.push(EnergyInterval {
            start: date(slot)?,
            end: date(stop)?,
            energy_wh: if complete { Some(total) } else { None },
            observed_energy_wh: if coverage != 0.0 { Some(total) } else { None },
            coverage_seconds: coverage,
            coverage_status: status,
            methods,
            flags,
            coverage_ranges: ranges,
        });
        slot = stop;
    }
    Ok(result)
}
