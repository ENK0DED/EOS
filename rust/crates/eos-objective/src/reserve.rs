//! Battery reserve for unplanned consumption.
//!
//! Port of `akkudoktoreos/optimization/reserve.py`: the constants, the time windows of the
//! reserve ([`default_reserve_time_windows`], [`reserve_window_mask`],
//! [`reserve_window_percent`]), [`ReserveTargets`] and [`reserve_targets`], which takes
//! the window flag per slot, the reserve as a margin on the load
//! ([`reserve_load_margin_wh`]) and the import threshold of a reserve window
//! ([`reserve_import_threshold_w`]).
//!
//! The optimizer plans the battery for the forecast load only. A reserve keeps energy in
//! the battery for consumption the forecast does not contain, during the time windows in
//! which it is likely and grid energy is expensive. The request applies the result as a
//! discharge floor of the battery (`StorageParams::discharge_floor_pct`) and as a penalty
//! of the objective (`ObjectiveSettings::reserve_targets`), or as load
//! (`PlanningProblem::load_margin_wh`, `reserve_mode = "load_margin"`).
//!
//! The functions with dates return the exceptions of the date-time arithmetic and of the
//! windows ([`eos_timewindow::Error`]).

use eos_numeric::py;
use eos_time::datetime::DateTime;
use eos_time::datetime::Units;
use eos_time::datetimeutil::{self, Formatted, Input, start_of_day};
use eos_time::error::PyError;
use eos_time::timedelta::Num;
use eos_timewindow::configabc::{
    AsWindow, C_DAY_NAMES, Failure, TimeWindow, TimeWindowInit, TimeWindowSequence, ValueTimeWindow,
};

use crate::Error;
use crate::datetimes;

/// Default start of the reserve window when only the reserve is configured: before the
/// first demand in the morning. `reserve.py:DEFAULT_RESERVE_WINDOW_START`.
pub const DEFAULT_RESERVE_WINDOW_START: &str = "06:00";

/// Default duration of the reserve window: until the end of the evening peak.
/// `reserve.py:DEFAULT_RESERVE_WINDOW_DURATION`.
pub const DEFAULT_RESERVE_WINDOW_DURATION: &str = "16 hours";

/// Returns the default reserve window, 06:00-22:00 every day in local time.
///
/// Port of `reserve.py:default_reserve_time_windows`: `TimeWindow.model_validate` of the
/// two default strings. The start time is validated as pydantic validates the string
/// (`datetimeutil.Time`'s validator, then the window drops its zone).
///
/// # Errors
///
/// The errors of the validation; none for the defaults.
pub fn default_reserve_time_windows() -> eos_timewindow::Result<TimeWindowSequence> {
    let start_time = datetimeutil::time_validate(&Input::Str(DEFAULT_RESERVE_WINDOW_START.into()))?;
    let mut init = TimeWindowInit::new(start_time);
    init.duration = Some(Input::Str(DEFAULT_RESERVE_WINDOW_DURATION.into()));
    // The two constants always validate; a failure would be pydantic's `ValidationError`,
    // which the port has no class for, so it is handed on as the failure itself.
    let window = TimeWindow::new(init, &C_DAY_NAMES).map_err(|e| match e.failure {
        Failure::Raised(error) => error,
        Failure::Constraint(constraint) => eos_timewindow::Error::value(constraint.message()),
    })?;
    Ok(TimeWindowSequence::new(vec![window]))
}

/// Returns whether each slot starts inside a reserve window.
///
/// Port of `reserve.py:reserve_window_mask`: one flag per slot `start_slot ..
/// end_slot - 1`, `windows.contains(slot0_datetime.add(seconds=slot * slot_seconds))`.
///
/// - `windows`: reserve windows in local wall-clock time.
/// - `slot0_datetime`: start of slot 0, in the local time zone the windows are read in.
/// - `slot_seconds`: slot duration \[s\], an int or a float (`slot * slot_seconds` is an
///   int product of Python or a float one).
///
/// # Errors
///
/// The errors of the date-time arithmetic and of the windows; `AttributeError` for a
/// `datetime.datetime` (it has no `add`) when there is a slot, raised before the product
/// `slot * slot_seconds` is converted for `add`.
pub fn reserve_window_mask<W: AsWindow>(
    windows: &TimeWindowSequence<W>,
    slot0_datetime: &DateTime,
    start_slot: i64,
    end_slot: i64,
    slot_seconds: Num,
) -> eos_timewindow::Result<Vec<bool>> {
    let mut mask = Vec::new();
    for slot in start_slot..end_slot {
        let moment = datetimes::add_slot(slot0_datetime, slot, slot_seconds)?;
        mask.push(windows.contains(&moment, None)?);
    }
    Ok(mask)
}

/// A window of the reserve: `getattr(window, "value", None)`.
pub trait ReserveWindow: AsWindow {
    /// The `value` of a value time window, `None` for a plain window.
    fn reserve_value(&self) -> Option<f64>;
}

impl ReserveWindow for TimeWindow {
    fn reserve_value(&self) -> Option<f64> {
        None
    }
}

impl ReserveWindow for ValueTimeWindow {
    fn reserve_value(&self) -> Option<f64> {
        self.value
    }
}

/// Returns the reserve of each slot.
///
/// Port of `reserve.py:reserve_window_percent`. A slot that starts inside a window takes
/// the `value` of the first window that contains it (value time windows), otherwise
/// `reserve_percent`. Outside the windows, or inside a window without a value when
/// `reserve_percent` is `None`, the slot has no reserve (`None`).
///
/// # Errors
///
/// As [`reserve_window_mask`].
pub fn reserve_window_percent<W: ReserveWindow>(
    windows: &TimeWindowSequence<W>,
    reserve_percent: Option<f64>,
    slot0_datetime: &DateTime,
    start_slot: i64,
    end_slot: i64,
    slot_seconds: Num,
) -> eos_timewindow::Result<Vec<Option<f64>>> {
    let mut percent = Vec::new();
    for slot in start_slot..end_slot {
        let moment = datetimes::add_slot(slot0_datetime, slot, slot_seconds)?;
        let mut value = None;
        for window in &windows.windows {
            if window.window().contains(&moment, None)? {
                value = match window.reserve_value() {
                    Some(own) => Some(own),
                    None => reserve_percent,
                };
                break;
            }
        }
        percent.push(value);
    }
    Ok(percent)
}

/// `dt.add(days=days)` or `dt.subtract(days=days)` of a pendulum date-time.
fn days(count: i64) -> Units {
    Units {
        days: Num::Int(count),
        ..Units::default()
    }
}

/// `int()` or `math.ceil()` of a float that is whole: Python's errors for NaN and the
/// infinities, and the nearest bound of 64 bits for an int beyond them (it is compared
/// with slot numbers only).
fn whole(value: f64) -> Result<i64, PyError> {
    if value.is_nan() {
        return Err(PyError::value("cannot convert float NaN to integer"));
    }
    if value.is_infinite() {
        return Err(PyError::overflow(
            "cannot convert float infinity to integer",
        ));
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a whole float; the cast saturates at the bounds of 64 bits"
    )]
    Ok(value as i64)
}

/// Returns the occurrences of a window that overlap a period: start and end of each as
/// elapsed seconds since `first`, in order of time.
///
/// Port of `reserve.py:_window_occurrences`. An occurrence belongs to the calendar day it
/// starts on (date, weekday and month restrictions apply to that day) and may have started
/// before the period. `last` is the exclusive end of the period.
fn window_occurrences(
    window: &TimeWindow,
    first: &DateTime,
    last: &DateTime,
) -> eos_timewindow::Result<Vec<(f64, f64)>> {
    // `max(1, math.ceil(window.duration.total_seconds() / 86400) + 1)`
    let days_back = py::max(
        1,
        whole((window.duration.total_seconds() / 86400.0).ceil())?.saturating_add(1),
    );
    let mut day = start_of_day(&start_of_day(first)?.subtract(&days(days_back))?)?;
    let period_seconds = last.minus_datetime(first)?.total_seconds();
    // `to_duration(0)`
    let Formatted::Value(zero) = datetimeutil::to_duration(&Input::Int(0), &Input::None)? else {
        return Err(eos_timewindow::Error::value("Expected a duration"));
    };
    let mut occurrences = Vec::new();
    while last.minus_datetime(&day)?.total_seconds() > 0.0 {
        let start = window.earliest_start_time(&zero, Some(&day))?;
        let available = window.available_duration(Some(&day))?;
        if let (Some(start), Some(available)) = (start, available) {
            let begin = start.minus_datetime(first)?.total_seconds();
            let end = begin + available.total_seconds();
            if end > py::max(begin, 0.0) && begin < period_seconds {
                occurrences.push((begin, end));
            }
        }
        day = start_of_day(&day.add(&days(1))?)?;
    }
    Ok(occurrences)
}

/// Returns the parts of `begin ... end` that none of the covered periods contains.
///
/// Port of `reserve.py:_uncovered`.
fn uncovered(begin: f64, end: f64, covered: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut parts = vec![(begin, end)];
    for &(covered_begin, covered_end) in covered {
        let mut remaining = Vec::new();
        for &(part_begin, part_end) in &parts {
            if covered_end <= part_begin || covered_begin >= part_end {
                remaining.push((part_begin, part_end));
                continue;
            }
            if covered_begin > part_begin {
                remaining.push((part_begin, covered_begin));
            }
            if covered_end < part_end {
                remaining.push((covered_end, part_end));
            }
        }
        parts = remaining;
    }
    parts
}

/// The battery and the run of [`reserve_load_margin_wh`]: its arguments between the
/// windows and the first slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarginBattery {
    /// Reserve of windows without a value \[%\], `None` for none.
    pub reserve_percent: Option<f64>,
    /// Minimum SoC of the battery \[%\].
    pub min_soc_percent: f64,
    /// Maximum SoC of the battery \[%\]; the reserve is kept within the range.
    pub max_soc_percent: f64,
    /// Capacity of the battery \[Wh\].
    pub capacity_wh: f64,
}

/// Returns the load per slot that stands for the reserve of a battery \[Wh\].
///
/// Port of `reserve.py:reserve_load_margin_wh`. The reserve as a margin on the load
/// forecast (`reserve_mode = "load_margin"`): the energy between the minimum SoC and the
/// reserve is consumption the forecast may miss during a window. Every occurrence of a
/// window that begins after the time of the run stands for that energy once, spread evenly
/// over its duration: a slot carries the share of the time it overlaps the occurrence, also
/// where a window does not start or end on a slot boundary.
///
/// An occurrence that has begun carries no margin, and neither does the time of a window
/// listed after it that it covers. Where windows overlap, the first window applies for the
/// time they share; the later window keeps its rate for the rest of its time.
///
/// - `slot0_datetime`: start of slot 0, in the local time zone the windows are read in.
/// - `slot_seconds`: slot duration \[s\], an int or a float.
/// - `first_slot_fraction`: part of the first slot still ahead, in (0, 1] (Python default
///   1.0); gives the time of the run.
///
/// One margin per slot `start_slot ... end_slot - 1`; 0.0 outside the windows and in an
/// occurrence that has begun.
///
/// # Errors
///
/// The errors of the date-time arithmetic and of the windows, as
/// [`reserve_window_mask`]; `OverflowError` of `int()` and `math.ceil` for a slot duration
/// so short that a window ends after infinitely many slots.
pub fn reserve_load_margin_wh<W: ReserveWindow>(
    windows: &TimeWindowSequence<W>,
    battery: &MarginBattery,
    slot0_datetime: &DateTime,
    start_slot: i64,
    end_slot: i64,
    slot_seconds: Num,
    first_slot_fraction: f64,
) -> eos_timewindow::Result<Vec<f64>> {
    let count = py::max(end_slot.saturating_sub(start_slot), 0);
    let mut margin = vec![0.0; usize::try_from(count).expect("not negative")];
    if count == 0 {
        return Ok(margin);
    }
    let first = datetimes::add_slot(slot0_datetime, start_slot, slot_seconds)?;
    let last = datetimes::add_slot(slot0_datetime, end_slot, slot_seconds)?;
    let seconds = slot_seconds.as_f64();
    let now = (1.0 - first_slot_fraction) * seconds;
    let mut covered: Vec<(f64, f64)> = Vec::new();
    for window in &windows.windows {
        let percent = match window.reserve_value() {
            Some(own) => Some(own),
            None => battery.reserve_percent,
        };
        let mut reserve_wh = 0.0;
        if let Some(percent) = percent {
            let percent = py::min(
                py::max(percent, battery.min_soc_percent),
                battery.max_soc_percent,
            );
            reserve_wh = (percent - battery.min_soc_percent) / 100.0 * battery.capacity_wh;
        }
        let occurrences = window_occurrences(window.window(), &first, &last)?;
        for &(begin, end) in &occurrences {
            if begin <= now + 1e-6 {
                // Begun: nothing can be charged ahead of it any more.
                continue;
            }
            // An occurrence ends after it begins.
            let rate_wh_per_second = reserve_wh / (end - begin);
            for (part_begin, part_end) in uncovered(begin, end, &covered) {
                // An occurrence that has not begun lies in a period of positive length:
                // the slot duration is positive.
                let floor = py::floor_div(part_begin, seconds).map_err(|_| {
                    eos_timewindow::Error::value("the slot duration of a reserve margin is 0")
                })?;
                let lowest = py::max(whole(floor)?, 0);
                let highest = py::min(whole((part_end / seconds).ceil())?, count);
                for index in lowest..highest {
                    #[allow(clippy::cast_precision_loss, reason = "a slot number, exact")]
                    let (this, next) = (index as f64, (index + 1) as f64);
                    let overlap =
                        py::min(part_end, next * seconds) - py::max(part_begin, this * seconds);
                    if overlap > 0.0 {
                        margin[usize::try_from(index).expect("from 0 on")] +=
                            rate_wh_per_second * overlap;
                    }
                }
            }
        }
        covered.extend(occurrences);
    }
    Ok(margin)
}

/// Reserve of one run, indexed from the current slot.
///
/// Port of the frozen dataclass `reserve.py:ReserveTargets`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReserveTargets {
    /// SoC planned discharge must not go below, per slot \[%\]. 0.0 outside the windows
    /// (the battery minimum applies).
    pub floor_percent: Vec<f64>,
    /// SoC required at each slot boundary \[%\]: index 0 is the start of the current slot,
    /// index `i` the start of slot `i` and the last one the end of the run. 0.0 means no
    /// requirement.
    pub required_percent: Vec<f64>,
    /// Number of leading window slots of a run that started inside a window below the
    /// reserve; they keep the start SoC unless a cheaper earlier slot of the window can
    /// refill the reserve for them.
    pub relaxed_slots: i64,
}

/// The reserve of [`reserve_targets`]: one value for all slots or one per slot.
///
/// The Python parameter is `Union[float, Sequence[float]]`; an int or a bool counts as
/// the one value (`isinstance(reserve_percent, (int, float))`), converted with `float()`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReservePercent {
    /// One reserve for all slots \[%\].
    One(f64),
    /// One reserve per slot \[%\], at least one per slot of the run.
    PerSlot(Vec<f64>),
}

/// Returns the discharge floor and the required SoC of one run.
///
/// Port of `reserve.py:reserve_targets`.
///
/// - `reserve_percent`: the reserve (see `reserve_window_percent`; only window slots are
///   read).
/// - `in_window`: the window flag per slot from the current slot on.
/// - `start_soc_percent`: state of charge at the start of the current slot \[%\].
/// - `import_price_per_wh`: import price per slot from the current slot on \[EUR/Wh\].
///   Used only when the run starts inside a window below the reserve, to refill it at the
///   cheapest price; `None` (or too short) keeps the start SoC for that window.
/// - `round_trip_efficiency`: charging times discharging efficiency of the battery,
///   (0, 1]; another value counts as 1.
///
/// # Errors
///
/// `ValueError("reserve_percent needs one value per slot")` for fewer values per slot
/// than slots.
pub fn reserve_targets(
    reserve_percent: &ReservePercent,
    in_window: &[bool],
    start_soc_percent: f64,
    import_price_per_wh: Option<&[f64]>,
    round_trip_efficiency: f64,
) -> Result<ReserveTargets, Error> {
    let slots = in_window.len();
    let percent = match reserve_percent {
        ReservePercent::One(value) => vec![*value; slots],
        ReservePercent::PerSlot(values) => {
            if values.len() < slots {
                return Err(Error::value("reserve_percent needs one value per slot"));
            }
            values.clone()
        }
    };
    let mut floor: Vec<f64> = in_window
        .iter()
        .enumerate()
        .map(|(slot, &inside)| if inside { percent[slot] } else { 0.0 })
        .collect();

    // Started inside a window below the reserve: hold the start SoC, refill where it pays.
    let mut relaxed = 0;
    if slots != 0 && in_window[0] && start_soc_percent < percent[0] {
        while relaxed < slots && in_window[relaxed] {
            relaxed += 1;
        }
        let held = py::max(start_soc_percent, 0.0);
        for (slot, value) in floor.iter_mut().enumerate().take(relaxed) {
            *value = py::min(held, percent[slot]);
        }
        // Refill at the cheapest price: a later slot of this window needs the reserve again
        // if an earlier slot of the window was cheaper by more than the round-trip losses.
        let prices = import_price_per_wh.unwrap_or(&[]);
        let efficiency = if 0.0 < round_trip_efficiency && round_trip_efficiency <= 1.0 {
            round_trip_efficiency
        } else {
            1.0
        };
        if prices.len() >= relaxed {
            let mut cheapest = f64::INFINITY;
            for slot in 0..relaxed {
                let price = prices[slot];
                if !price.is_finite() {
                    continue;
                }
                // The efficiency lies in (0, 1]: no division by zero.
                if slot > 0 && cheapest / efficiency < price {
                    floor[slot] = percent[slot];
                }
                cheapest = py::min(cheapest, price);
            }
        }
    }

    // A boundary is required when a window slot starts or ends there: the reserve has to be
    // there when the window opens and still when it closes.
    let mut required = vec![0.0; slots + 1];
    for boundary in 1..=slots {
        let mut value = if in_window[boundary - 1] {
            floor[boundary - 1]
        } else {
            0.0
        };
        if boundary < slots && in_window[boundary] {
            value = py::max(value, floor[boundary]);
        }
        required[boundary] = value;
    }

    Ok(ReserveTargets {
        floor_percent: floor,
        required_percent: required,
        relaxed_slots: i64::try_from(relaxed).expect("a count of slots"),
    })
}

/// Returns the grid import above which a battery covers the house inside a reserve window.
///
/// Port of `reserve.py:reserve_import_threshold_w`: the planned import of the slot \[W\],
/// rounded up to a whole watt (`float(math.ceil(max(planned_import_w, 0.0) - 1e-9))`).
/// Every watt above it, the ordinary deviation of the load from its forecast included, is
/// consumption the plan does not contain and comes from the reserve.
///
/// # Errors
///
/// `ValueError` for a NaN ("cannot convert float NaN to integer") and `OverflowError` for
/// an infinite import ("cannot convert float infinity to integer").
pub fn reserve_import_threshold_w(planned_import_w: f64) -> Result<f64, Error> {
    let raised = py::max(planned_import_w, 0.0) - 1e-9;
    if raised.is_nan() {
        return Err(Error::value("cannot convert float NaN to integer"));
    }
    if raised.is_infinite() {
        return Err(Error::Model(eos_models::Error::Overflow(
            "cannot convert float infinity to integer".to_owned(),
        )));
    }
    // `float()` of the int: exact for every whole float, and `+ 0.0` for the int 0 of a
    // ceiling of -1e-9.
    Ok(raised.ceil() + 0.0)
}
