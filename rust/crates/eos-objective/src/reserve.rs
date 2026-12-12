//! Battery reserve for unplanned consumption.
//!
//! Port of `akkudoktoreos/optimization/reserve.py`: the constants, the time windows of the
//! reserve ([`default_reserve_time_windows`], [`reserve_window_mask`],
//! [`reserve_window_percent`]), [`ReserveTargets`] and [`reserve_targets`], which takes
//! the window flag per slot.
//!
//! The optimizer plans the battery for the forecast load only. A reserve keeps energy in
//! the battery for consumption the forecast does not contain, during the time windows in
//! which it is likely and grid energy is expensive. The request applies the result as a
//! discharge floor of the battery (`StorageParams::discharge_floor_pct`) and as a penalty
//! of the objective (`ObjectiveSettings::reserve_targets`).
//!
//! The functions with dates return the exceptions of the date-time arithmetic and of the
//! windows ([`eos_timewindow::Error`]).

use eos_numeric::py;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{self, Input};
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
/// `datetime.datetime` (it has no `add`) when there is a slot.
pub fn reserve_window_mask<W: AsWindow>(
    windows: &TimeWindowSequence<W>,
    slot0_datetime: &DateTime,
    start_slot: i64,
    end_slot: i64,
    slot_seconds: Num,
) -> eos_timewindow::Result<Vec<bool>> {
    let mut mask = Vec::new();
    for slot in start_slot..end_slot {
        let moment =
            datetimes::add_seconds(slot0_datetime, datetimes::slot_offset(slot, slot_seconds)?)?;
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
        let moment =
            datetimes::add_seconds(slot0_datetime, datetimes::slot_offset(slot, slot_seconds)?)?;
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
