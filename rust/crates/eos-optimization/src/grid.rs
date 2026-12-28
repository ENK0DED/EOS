//! `optimization/request/grid.py`: the time grid and the forecast series of a planning.
//!
//! The planning runs on a grid of 900 or 3600 s slots that starts at the slot containing
//! the run time (the EMS start) and covers the control horizon, followed by a tail of
//! forecast that only serves the value of stored energy. Forecasts are read on the grid of
//! the local day, in energy per slot (Wh) and price per Wh. Missing values inside the
//! control horizon are an error; a tail that is not completely covered is shortened to the
//! part that is.

use eos_time::datetime::{DateTime, Units};
use eos_time::duration::interval;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;

use crate::error::{Error, Result};
use crate::forecast::{
    ForecastCoverage, ForecastCoverageWindow, MAX_FORECAST_SLOTS, PredictionSource,
    bounded_forecast_array,
};
use crate::pyops::{ceil_int, floor_int, format_g, trunc_int};

/// `(later - earlier).total_seconds()` of two pendulum date-times (an `Interval`).
///
/// # Errors
///
/// The `TypeError` of a naive and an aware date-time.
pub fn seconds_between(later: &DateTime, earlier: &DateTime) -> Result<f64> {
    Ok(interval(earlier, later, false)?.total_seconds())
}

/// `moment.add(seconds=seconds)` of pendulum.
///
/// # Errors
///
/// The `OverflowError` of a date beyond the calendar.
pub fn add_seconds(moment: &DateTime, seconds: i64) -> Result<DateTime> {
    Ok(moment.add(&Units {
        seconds: Num::Int(seconds),
        ..Units::default()
    })?)
}

/// `moment.add(hours=hours)` of pendulum.
///
/// # Errors
///
/// The `OverflowError` of a date beyond the calendar.
pub fn add_hours(moment: &DateTime, hours: i64) -> Result<DateTime> {
    Ok(moment.add(&Units {
        hours: Num::Int(hours),
        ..Units::default()
    })?)
}

/// The slot grid of one planning: `grid.py:TimeGrid`.
#[derive(Debug, Clone)]
pub struct TimeGrid {
    /// Slot duration \[s\], 900 or 3600.
    pub interval_seconds: i64,
    /// Start of slot 0 (the run time rounded down to the grid).
    pub start: DateTime,
    /// Moment of the run (within slot 0, or equal to its start).
    pub observation: DateTime,
    /// Start of the local day of `start`; forecasts are read from there.
    pub origin: DateTime,
    /// Index of `start` on the grid that begins at `origin`.
    pub first: i64,
    /// Number of slots of the control horizon.
    pub control_slots: i64,
    /// Tail the configuration asks for, bounded by the forecast budget.
    pub requested_tail_slots: i64,
    /// Forecast duration of the configuration \[h\].
    pub prediction_hours: i64,
    /// Tail the configuration asks for, only for reports.
    pub configured_tail_slots: i64,
}

impl TimeGrid {
    // The control bound is inclusive. A prediction horizon is bounded in hours
    // even when runtime overrides avoid building all four live arrays.
    pub(crate) fn check_size(&self) -> Result<()> {
        let per_hour = self.slots_per_hour();
        if self.control_slots > MAX_FORECAST_SLOTS as i64 {
            return Err(Error::value(format!(
                "optimization.horizon_hours={} at optimization.interval_sec={} requires {} control slots. The maximum is {MAX_FORECAST_SLOTS}.",
                self.control_slots / per_hour,
                self.interval_seconds,
                self.control_slots
            )));
        }
        if self.prediction_hours > MAX_FORECAST_SLOTS as i64 {
            return Err(Error::value(format!(
                "prediction.hours={} exceeds the maximum of {MAX_FORECAST_SLOTS} hours.",
                self.prediction_hours
            )));
        }
        if self.configured_tail_slots < 0 {
            return Err(Error::value(format!(
                "optimization.tail_horizon_hours={} must be at least 0.",
                self.configured_tail_slots / per_hour
            )));
        }
        Ok(())
    }

    pub(crate) fn forecast_slots(&self) -> Option<i64> {
        self.prediction_hours
            .checked_mul(self.slots_per_hour())?
            .checked_add(self.first)
    }

    pub(crate) fn check_live_forecast(&self) -> Result<()> {
        let slots = self.forecast_slots().ok_or_else(|| Error::value(format!(
            "prediction.hours={} overflows the live forecast grid. Use fewer than {MAX_FORECAST_SLOTS} slots.",
            self.prediction_hours
        )))?;
        if slots >= MAX_FORECAST_SLOTS as i64 {
            return Err(Error::value(format!(
                "prediction.hours={} at optimization.interval_sec={} requires {slots} live forecast slots, including {} from local midnight. Reduce prediction.hours to use fewer than {MAX_FORECAST_SLOTS} slots.",
                self.prediction_hours, self.interval_seconds, self.first
            )));
        }
        Ok(())
    }

    /// `slot_duration_h`: the slot duration \[h\].
    #[must_use]
    pub fn slot_duration_h(&self) -> f64 {
        self.interval_seconds as f64 / 3600.0
    }

    /// `slots_per_hour`: `3600 // interval_seconds`.
    #[must_use]
    pub fn slots_per_hour(&self) -> i64 {
        eos_numeric::py::floor_div_int(3600, self.interval_seconds).unwrap_or(0)
    }

    /// `first_slot_fraction`: the part of slot 0 still ahead of the run (1.0 on a slot
    /// boundary, and where the run lies outside slot 0).
    ///
    /// # Errors
    ///
    /// The `TypeError` of a naive and an aware date-time.
    pub fn first_slot_fraction(&self) -> Result<f64> {
        let elapsed = seconds_between(&self.observation, &self.start)?;
        let interval = self.interval_seconds as f64;
        if elapsed <= 0.0 || elapsed >= interval {
            return Ok(1.0);
        }
        Ok((interval - elapsed) / interval)
    }

    /// `slot_start(slot)`: the start of a slot.
    ///
    /// # Errors
    ///
    /// The `OverflowError` of a date beyond the calendar.
    pub fn slot_start(&self, slot: i64) -> Result<DateTime> {
        let seconds = slot
            .checked_mul(self.interval_seconds)
            .ok_or_else(|| Error::new("OverflowError", "date value out of range"))?;
        add_seconds(&self.start, seconds)
    }

    /// `slot_of(moment, round_up=...)`: the slot index of a moment relative to slot 0 (may
    /// be negative).
    ///
    /// # Errors
    ///
    /// The errors of the conversion to the zone of `start` and of the subtraction.
    pub fn slot_of(&self, moment: &DateTime, round_up: bool) -> Result<i64> {
        let local = match self.start.timezone() {
            Some(zone) => moment.in_timezone(&TzArg::Tz(zone.clone()))?,
            None => moment.clone(),
        };
        let exact = seconds_between(&local, &self.start)? / self.interval_seconds as f64;
        let slot = if round_up {
            ceil_int(exact - 1e-9)
        } else {
            floor_int(exact + 1e-9)
        };
        slot.ok_or_else(|| Error::value("cannot convert float NaN to integer"))
    }
}

/// The sizes of a grid: the arguments of `build_time_grid`.
#[derive(Debug, Clone)]
pub struct GridSizes {
    /// `optimization.interval_sec`.
    pub interval_seconds: i64,
    /// `optimization.horizon_hours`.
    pub horizon_hours: i64,
    /// `optimization.tail_horizon_hours`.
    pub tail_horizon_hours: i64,
    /// `prediction.hours`.
    pub prediction_hours: Option<i64>,
}

/// Builds the grid of a planning from the configured sizes and the EMS times.
///
/// Port of `grid.py:build_time_grid`.
///
/// # Errors
///
/// `ValueError` for an unsupported interval or an invalid or oversized horizon.
pub fn build_time_grid(
    sizes: &GridSizes,
    start: &DateTime,
    observation: &DateTime,
) -> Result<TimeGrid> {
    let grid = measure_grid(sizes, start, observation)?;
    grid.check_size()?;
    Ok(grid)
}

// Keep representable counts available to diagnostics, even for an oversized run.
pub(crate) fn measure_grid(
    sizes: &GridSizes,
    start: &DateTime,
    observation: &DateTime,
) -> Result<TimeGrid> {
    let interval_seconds = sizes.interval_seconds;
    if interval_seconds != 900 && interval_seconds != 3600 {
        return Err(Error::value(format!(
            "The optimization interval must be 900 or 3600 s, not {interval_seconds}."
        )));
    }
    let prediction_hours = match sizes.prediction_hours {
        Some(hours) if hours > 0 => hours,
        _ => return Err(Error::value("Configure a positive prediction horizon.")),
    };
    let per_hour = 3600 / interval_seconds;
    let slots = |name, hours: i64, maximum| {
        hours.checked_mul(per_hour).ok_or_else(|| {
            Error::value(format!(
                "{name}={hours} exceeds the maximum of {maximum} hours at \
                 optimization.interval_sec={interval_seconds}."
            ))
        })
    };
    let limit = MAX_FORECAST_SLOTS as i64;
    let control = slots(
        "optimization.horizon_hours",
        sizes.horizon_hours,
        limit / per_hour,
    )?;
    if control <= 0 {
        return Err(Error::value(
            "Forecast does not cover the positive control horizon.",
        ));
    }
    let budget = 0_i64.max(slots("prediction.hours", prediction_hours, limit)? - control);
    let configured_tail = slots(
        "optimization.tail_horizon_hours",
        sizes.tail_horizon_hours,
        i64::MAX / per_hour,
    )?;
    let origin = start.start_of("day")?;
    let first = trunc_int(seconds_between(start, &origin)? / interval_seconds as f64)
        .ok_or_else(|| Error::value("Invalid local forecast start."))?;
    Ok(TimeGrid {
        interval_seconds,
        start: start.clone(),
        observation: observation.clone(),
        origin,
        first,
        control_slots: control,
        requested_tail_slots: configured_tail.min(budget),
        prediction_hours,
        configured_tail_slots: configured_tail,
    })
}

/// Forecast series on the grid, from slot 0, control horizon plus effective tail:
/// `grid.py:Forecasts`. Slot 0 is not reduced to the part still ahead.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Forecasts {
    /// PV generation per slot \[Wh\].
    pub pv_wh: Vec<f64>,
    /// Base load per slot \[Wh\].
    pub load_wh: Vec<f64>,
    /// Import price per slot \[EUR/Wh\].
    pub price_per_wh: Vec<f64>,
    /// Feed-in tariff per slot \[EUR/Wh\].
    pub tariff_per_wh: Vec<f64>,
    /// Length of the control part.
    pub control_slots: usize,
    /// The common-length series from midnight (pv, load, prices, tariffs), for the
    /// compatibility answers.
    pub midnight_series: Option<[Vec<f64>; 4]>,
    /// Series that end before the requested tail, only for reports.
    pub tail_limited_by: Vec<String>,
    /// Display series given to the compatibility endpoint.
    pub display_temperatures: Option<Vec<Option<f64>>>,
}

impl Forecasts {
    /// `tail_slots`: the slots of the effective tail (`len(pv_wh) - control_slots`).
    #[must_use]
    pub fn tail_slots(&self) -> i64 {
        self.pv_wh.len() as i64 - self.control_slots as i64
    }
}

/// Reads one forecast series on the local-day grid, without filling gaps.
///
/// Port of `grid.py:read_series`: `supplied` values are taken as they are; otherwise the
/// series is read from the origin of the grid to `start + prediction_hours`; `energy`
/// converts power \[W\] to energy per slot \[Wh\]. The request updates the providers.
///
/// # Errors
///
/// The errors of the source and of [`bounded_forecast_array`].
pub fn read_series(
    prediction: &mut dyn PredictionSource,
    grid: &TimeGrid,
    key: &str,
    energy: bool,
    supplied: Option<&[f64]>,
) -> Result<Vec<f64>> {
    if let Some(values) = supplied {
        return Ok(values.to_vec());
    }
    grid.check_live_forecast()?;
    let end = add_hours(&grid.start, grid.prediction_hours)?;
    let series = prediction.key_to_raw_series(key)?;
    let mut values = bounded_forecast_array(
        series.as_ref(),
        grid.origin.timestamp()?,
        end.timestamp()?,
        grid.interval_seconds,
    )?;
    if energy {
        let factor = grid.interval_seconds as f64 / 3600.0;
        for value in &mut values {
            *value *= factor;
        }
    }
    Ok(values)
}

/// `_valid_forecast_slots` for one value: finite, and not negative where `nonnegative`.
fn valid_forecast_slot(value: f64, nonnegative: bool) -> bool {
    value.is_finite() && (!nonnegative || value >= 0.0)
}

/// The end of the contiguous usable stretch of `values[start:]`, capped at `limit`: finite
/// values, with `nonnegative` also none below zero.
///
/// Port of `grid.py:finite_prefix`, with Python's slice: a start beyond the end gives the
/// capped end, which may lie before `start`.
#[must_use]
pub fn finite_prefix(values: &[f64], start: i64, limit: i64, nonnegative: bool) -> i64 {
    let mut end = (values.len() as i64).min(limit);
    let (from, to) = slice_bounds(values.len(), start, end);
    if let Some(offset) = values[from..to]
        .iter()
        .position(|&value| !valid_forecast_slot(value, nonnegative))
    {
        end = start + offset as i64;
    }
    end
}

/// The bounds of `values[start:end]` of Python (negative indexes count from the end).
fn slice_bounds(len: usize, start: i64, end: i64) -> (usize, usize) {
    let len = len as i64;
    let clamp = |index: i64| -> i64 {
        if index < 0 {
            (index + len).max(0)
        } else {
            index.min(len)
        }
    };
    let from = clamp(start);
    let to = clamp(end).max(from);
    (from as usize, to as usize)
}

/// `values[start:end]` of Python.
fn slice(values: &[f64], start: i64, end: i64) -> Vec<f64> {
    let (from, to) = slice_bounds(values.len(), start, end);
    values[from..to].to_vec()
}

/// Checks the series and cuts them to the control horizon plus the effective tail.
///
/// Port of `grid.py:slice_forecasts`. The tail ends before the first slot without a finite
/// value or with negative PV or load. The request logs the warning for a shortened tail
/// using [`tail_shortened_message`].
///
/// # Errors
///
/// `ForecastCoverageError` (with the coverage of the series) for an empty forecast, one
/// that does not cover the control horizon, missing or invalid values in it, or negative
/// PV or load energy.
pub fn slice_forecasts(
    grid: &TimeGrid,
    pv: &[f64],
    load: &[f64],
    prices: &[f64],
    tariffs: &[f64],
) -> Result<Forecasts> {
    let first = grid.first;
    let last = first + grid.control_slots;
    let stop = last + grid.requested_tail_slots;
    let forecast_series = [
        ("load", load, true),
        ("pv", pv, true),
        ("import price", prices, false),
        ("feed-in tariff", tariffs, false),
    ];
    // Common-length slicing would hide valid slots in the longer series.
    let window = |start: i64, end: i64| -> ForecastCoverageWindow {
        let valid = |values: &[f64], nonnegative: bool| -> i64 {
            let (from, to) = slice_bounds(values.len(), start, end);
            values[from..to]
                .iter()
                .filter(|&&value| valid_forecast_slot(value, nonnegative))
                .count() as i64
        };
        ForecastCoverageWindow {
            requested_slots: end - start,
            pv: valid(pv, true),
            load: valid(load, true),
            import_price: valid(prices, false),
            feed_in_tariff: valid(tariffs, false),
        }
    };
    let coverage_error = |message: String| -> Error {
        Error::forecast_coverage(
            message,
            ForecastCoverage {
                control: window(first, last),
                tail: window(last, stop),
            },
        )
    };
    let prefix_ends: Vec<(&str, i64)> = forecast_series
        .iter()
        .map(|&(name, values, nonnegative)| (name, finite_prefix(values, first, stop, nonnegative)))
        .collect();
    let limiting: Vec<String> = prefix_ends
        .iter()
        .filter(|&&(_, end)| end < stop)
        .map(|&(name, _)| name.to_owned())
        .collect();
    let length = pv
        .len()
        .min(load.len())
        .min(prices.len())
        .min(tariffs.len());
    if length == 0 {
        return Err(coverage_error(
            "Forecast series must be nonempty.".to_owned(),
        ));
    }
    let (pv, load, prices, tariffs) = (
        &pv[..length],
        &load[..length],
        &prices[..length],
        &tariffs[..length],
    );
    if (length as i64) < last {
        return Err(coverage_error(
            "Forecast does not cover the positive control horizon.".to_owned(),
        ));
    }
    for (name, values) in [
        ("PV", pv),
        ("load", load),
        ("prices", prices),
        ("feed-in tariff", tariffs),
    ] {
        let missing: Vec<i64> = (first..last)
            .filter(|&index| !py_index(values, index).is_finite())
            .collect();
        if let Some(&index) = missing.first() {
            let left = add_seconds(&grid.origin, index * grid.interval_seconds)?;
            let right = add_seconds(&left, grid.interval_seconds)?;
            return Err(coverage_error(format!(
                "Missing or invalid {name} within the control horizon. First invalid \
                 interval: [{}, {}); {} invalid interval(s).",
                left.isoformat('T')?,
                right.isoformat('T')?,
                missing.len()
            )));
        }
    }
    if [pv, load]
        .iter()
        .any(|values| slice(values, first, last).iter().any(|&value| value < 0.0))
    {
        return Err(coverage_error(
            "PV and load energy must be nonnegative.".to_owned(),
        ));
    }
    // The shortest original prefix already accounts for the common-length cut.
    let available = prefix_ends
        .iter()
        .map(|&(_, end)| end)
        .min()
        .unwrap_or(stop)
        - first;
    let tail = 0_i64.max(available - grid.control_slots);
    let stop = first + grid.control_slots + tail;
    let cut = |values: &[f64]| slice(values, first, stop);
    Ok(Forecasts {
        pv_wh: cut(pv),
        load_wh: cut(load),
        price_per_wh: cut(prices),
        tariff_per_wh: cut(tariffs),
        control_slots: usize::try_from(grid.control_slots).unwrap_or(0),
        midnight_series: Some([
            pv.to_vec(),
            load.to_vec(),
            prices.to_vec(),
            tariffs.to_vec(),
        ]),
        tail_limited_by: limiting,
        display_temperatures: None,
    })
}

/// `values[index]` of Python for an index the caller checked to lie in `-len..len`.
fn py_index(values: &[f64], index: i64) -> f64 {
    let len = values.len() as i64;
    let position = if index < 0 { index + len } else { index };
    usize::try_from(position)
        .ok()
        .and_then(|position| values.get(position))
        .copied()
        .unwrap_or(f64::NAN)
}

/// The text of the warning for a shortened tail (`slice_forecasts`), for callers that log.
#[must_use]
pub fn tail_shortened_message(grid: &TimeGrid, forecasts: &Forecasts) -> String {
    let tail = forecasts.tail_slots();
    let slot_h = grid.slot_duration_h();
    format!(
        "Tail forecast shortened: requested {} h, effective {} h; limited by {}. \
         Continuation starts at slot {}.",
        format_g(grid.configured_tail_slots as f64 * slot_h),
        format_g(tail as f64 * slot_h),
        forecasts.tail_limited_by.join(", "),
        forecasts.control_slots as i64 + tail
    )
}
