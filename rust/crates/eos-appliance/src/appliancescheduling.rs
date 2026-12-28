//! Start slots of household appliances, what the planning may choose between: port of
//! `akkudoktoreos/devices/appliancescheduling.py`.
//!
//! A household appliance runs complete cycles of a fixed load profile. The plan chooses the
//! start slot of every cycle; this module computes which start slots are allowed from the
//! configuration (time windows, earliest start, deadline, cycles per day, minimum gap) and
//! the state of the appliance (cycles already completed today, a run in progress).
//!
//! The configuration is read through [`ApplianceSettings`], which the settings model of
//! the appliance (`HomeApplianceCommonSettings`, not ported here) implements. The logging
//! of the reference is not ported; the arguments of its messages are evaluated where they
//! can raise.

use std::collections::BTreeSet;
use std::fmt;

use eos_numeric::pyfmt::float_repr;
use eos_numeric::{CreateError, NdArray, size_to_string};
use eos_numeric::{PyException, py};
use eos_time::datetime::{Date, DateTime, DtClass, Replace, Units};
use eos_time::datetimeutil::{Formatted, Input, compare_datetimes, start_of_day, to_duration};
use eos_time::duration::Duration;
use eos_time::error::{Kind, PyError};
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;
use eos_timewindow::configabc::{TimeWindow, ValueTimeWindow};

use crate::appliancehistory::{OpenOrders, exact_rule_applies, safe_choices, touched_orders};
use crate::appliancemasks::{OrderMasks, check_day, check_moment, check_span, opens_on, shift};
use crate::pynum::{Int, Mask, UNMAPPABLE_BYTES, copy, push, reserve};

const MODULE: &str = "devices.appliancescheduling";

/// `STALE_RUN_FACTOR`: a run in progress whose start is more than this many run durations
/// ago is taken as a stale report.
pub const STALE_RUN_FACTOR: f64 = 2.0;
/// `START_GRACE_SECONDS`: a run that starts at most this many seconds after its slot began
/// counts as started at the slot start.
pub const START_GRACE_SECONDS: f64 = 120.0;

// ---------------------------------------------------------------- errors

/// An exception of the reference.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// An exception of Python's built-ins, of eos-time, eos-timewindow or numpy.
    Py(eos_timewindow::Error),
    /// `ApplianceDoesNotFitError(message)` (a `ValueError`): the runs of an appliance do
    /// not fit its windows, deadline and the horizon.
    DoesNotFit(String),
}

/// A result of the port.
pub type Result<T> = std::result::Result<T, Error>;

impl From<eos_timewindow::Error> for Error {
    fn from(error: eos_timewindow::Error) -> Self {
        Self::Py(error)
    }
}

impl From<PyError> for Error {
    fn from(error: PyError) -> Self {
        Self::Py(error.into())
    }
}

impl From<CreateError> for Error {
    /// numpy's errors of an array that cannot be created; an array above `MEMORY_BOUND`
    /// bytes, which the reference gets or not depending on its machine, is the typed
    /// `MemoryError` of the port, as the other sizes of this crate (`pynum`).
    fn from(error: CreateError) -> Self {
        match error {
            CreateError::Memory { .. } => PyError::new(Kind::MemoryError, error.to_string()).into(),
            other => Self::Py(other.into()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Py(e) => e.fmt(f),
            Self::DoesNotFit(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Py(e) => e.class_name(),
            Self::DoesNotFit(_) => "ApplianceDoesNotFitError",
        }
    }

    fn cause(&self) -> Option<&dyn PyException> {
        match self {
            Self::Py(e) => e.cause(),
            Self::DoesNotFit(_) => None,
        }
    }
}

fn value_error(message: &str) -> Error {
    PyError::value(message).into()
}

fn not_ported(message: impl Into<String>) -> Error {
    PyError::new(Kind::NotImplementedError, message).into()
}

// ---------------------------------------------------------------- settings

/// `ConsumerScheduleMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleMode {
    /// `ONCE`: a single run within the horizon.
    Once,
    /// `DAILY`: one run per local calendar day with a feasible full run.
    Daily,
}

/// `ConsumerDeadlinePolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadlinePolicy {
    /// `BEST_EFFORT`: run as early as possible when the deadline cannot be met.
    BestEffort,
    /// `STRICT`: keep the deadline.
    Strict,
}

/// The attributes of `HomeApplianceCommonSettings` that the scheduling reads, as the
/// settings model holds them after its validation.
///
/// Each method stands for the attribute of its name; see "eos-appliance" in
/// `rust/PORTING.md`.
pub trait ApplianceSettings {
    /// `device_id`.
    fn device_id(&self) -> &str;
    /// `schedule_mode`.
    fn schedule_mode(&self) -> ScheduleMode;
    /// `earliest_start_datetime`.
    fn earliest_start_datetime(&self) -> Option<&DateTime>;
    /// `deadline_datetime`.
    fn deadline_datetime(&self) -> Option<&DateTime>;
    /// `deadline_policy`.
    fn deadline_policy(&self) -> DeadlinePolicy;
    /// `effective_num_cycles` (a computed property, which may raise): an int without an
    /// upper bound (`num_cycles` has only `ge=1`).
    ///
    /// # Errors
    ///
    /// The errors of `cycle_time_windows.num_cycles()`.
    fn effective_num_cycles(&self) -> std::result::Result<Int, eos_timewindow::Error>;
    /// `min_cycle_gap_h`: an int without an upper bound (`ge=0`).
    fn min_cycle_gap_h(&self) -> Int;
    /// `time_windows.windows`, `None` for `time_windows` `None`.
    fn time_windows(&self) -> Option<&[TimeWindow]>;
    /// `cycle_time_windows.windows`, `None` for `cycle_time_windows` `None` (an empty
    /// sequence is the same as `None`: the reference reads `windows if sequence else []`).
    fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]>;
    /// `load_profile_power_w`.
    fn load_profile_power_w(&self) -> Option<&[f64]>;
    /// `load_profile_interval_seconds`: an int without an upper bound (`gt=0`).
    fn load_profile_interval_seconds(&self) -> Option<Int>;
    /// `duration_h`: an int of 1 to 24 (`gt=0, le=24`).
    fn duration_h(&self) -> Option<i64>;
    /// `consumption_wh`: an int without an upper bound (`gt=0`).
    fn consumption_wh(&self) -> Option<Int>;
}

// ---------------------------------------------------------------- helpers

/// `moment.add(seconds=seconds)`.
fn add_seconds(moment: &DateTime, seconds: f64) -> std::result::Result<DateTime, PyError> {
    shift(
        moment,
        &Units {
            seconds: Num::Float(seconds),
            ..Units::default()
        },
        true,
    )
}

/// `moment + duration`: pendulum's `_add_timedelta_`, the wall clock addition of the
/// standard library for a `datetime.datetime`.
fn plus(moment: &DateTime, duration: &Duration) -> std::result::Result<DateTime, PyError> {
    if moment.class == DtClass::Stdlib {
        moment.add_td(&duration.td)
    } else {
        moment.plus_duration(duration)
    }
}

/// `(later - earlier).total_seconds()`.
fn seconds_between(later: &DateTime, earlier: &DateTime) -> std::result::Result<f64, PyError> {
    Ok(later.minus_datetime(earlier)?.total_seconds())
}

/// `moment.timezone`, which a `datetime.datetime` does not have, and the `ValueError` of
/// the reference without one.
fn slot_zone(slot0: &DateTime) -> Result<TzArg> {
    if slot0.class == DtClass::Stdlib {
        return Err(PyError::new(
            Kind::AttributeError,
            "'datetime.datetime' object has no attribute 'timezone'",
        )
        .into());
    }
    match slot0.timezone() {
        Some(tz) => Ok(TzArg::Tz(tz.clone())),
        None => Err(value_error("The slot origin must have a timezone.")),
    }
}

/// `moment.in_timezone(timezone)`.
fn in_zone(moment: &DateTime, zone: &TzArg) -> std::result::Result<DateTime, PyError> {
    if moment.class == DtClass::Stdlib {
        return Err(PyError::new(
            Kind::AttributeError,
            "'datetime.datetime' object has no attribute 'in_timezone'",
        ));
    }
    moment.in_timezone(zone)
}

/// `to_duration(value)` without `as_string`.
fn duration_of(value: Input) -> Result<Duration> {
    match to_duration(&value, &Input::None)? {
        Formatted::Value(duration) => Ok(duration),
        Formatted::Text(_) => Err(not_ported("to_duration returned a string")),
    }
}

/// `to_duration(f"{seconds} seconds")` of a float.
fn duration_text(seconds: f64) -> Result<Duration> {
    duration_of(Input::Str(format!("{} seconds", float_repr(seconds))))
}

/// The most cycles whose lists and dicts the port keeps (`open_orders` keeps a list of the
/// windows of each cycle, `plan_appliance` a dict entry of start slots): the reference
/// keeps at least 64 bytes for each, so beyond `MEMORY_BOUND / 64` cycles it ends on the
/// memory of its machine.
pub const CYCLE_BOUND: usize = (eos_numeric::MEMORY_BOUND / 64) as usize;

/// The `MemoryError` of the cycle `CYCLE_BOUND`, before the reference would keep it.
fn too_many_cycles(num_cycles: &Int) -> Error {
    PyError::new(
        Kind::MemoryError,
        format!(
            "{num_cycles} cycles: the reference keeps at least 64 bytes for each, and the port \
             keeps no more than {CYCLE_BOUND} (whether the reference gets them depends on \
             the memory of its machine)"
        ),
    )
    .into()
}

/// `1 << cycle`.
fn bit(cycle: &Int) -> Result<Mask> {
    Ok(Mask::shift_one(cycle)?)
}

/// `sum(1 << run.cycle for run in runs)`.
fn cycle_sum<'r>(runs: impl IntoIterator<Item = &'r ApplianceRun>) -> Result<Mask> {
    let mut sum = Mask::zero();
    for run in runs {
        sum = sum.add(&bit(&run.cycle)?);
    }
    Ok(sum)
}

/// `np.zeros(n)` of a Python int: numpy refuses every dimension from `2**63` on (and
/// below `-2**63`) with the same error, so a dimension beyond `i128` is that of `i128`.
/// After numpy's checks of the dimension and of the bytes, from [`UNMAPPABLE_BYTES`] on,
/// which no machine maps, numpy's `MemoryError`; between [`MEMORY_BOUND`](eos_numeric::MEMORY_BOUND) and those, the
/// typed refusal of the port.
fn zeros(n: &Int) -> Result<Vec<f64>> {
    let dimension = n.to_i128().unwrap_or(if n.is_negative() {
        i128::MIN
    } else {
        i128::MAX
    });
    match NdArray::try_filled_signed(&[dimension], 0.0) {
        Ok(array) => Ok(array.into_vec()),
        Err(CreateError::Memory { shape, bytes }) if u128::from(bytes) >= UNMAPPABLE_BYTES => {
            Err(PyError::new(
                Kind::MemoryError,
                format!(
                    "Unable to allocate {} for an array with shape {shape} and data type \
                     float64",
                    size_to_string(bytes)
                ),
            )
            .into())
        }
        Err(error) => Err(error.into()),
    }
}

/// The position of a numpy index (a Python int) in an array of `len` values, or numpy's
/// errors: `IndexError` out of bounds, `OverflowError` from `2**63` to `2**64` (numpy
/// tries an unsigned C long), `IndexError` for an int beyond.
fn position(index: &Int, len: usize) -> Result<usize> {
    let Some(small) = index.to_i64() else {
        let unsigned = !index.is_negative() && index.to_i128().is_some_and(|v| v < 1 << 64);
        return Err(if unsigned {
            PyError::overflow("Python int too large to convert to C long")
        } else {
            PyError::new(
                Kind::IndexError,
                "only integers, slices (`:`), ellipsis (`...`), numpy.newaxis (`None`) and \
                 integer or boolean arrays are valid indices",
            )
        }
        .into());
    };
    let size = i64::try_from(len).unwrap_or(i64::MAX);
    let wrapped = if small < 0 {
        small.checked_add(size)
    } else {
        Some(small)
    };
    if let Some(wrapped) = wrapped
        && (0..size).contains(&wrapped)
    {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        return Ok(wrapped as usize);
    }
    Err(PyError::new(
        Kind::IndexError,
        format!("index {small} is out of bounds for axis 0 with size {len}"),
    )
    .into())
}

/// A slot of the port: an int below `total_slots` (an `i64`), which the reference has
/// checked before.
fn slot_index(slot: &Int) -> Result<i64> {
    slot.to_i64()
        .ok_or_else(|| not_ported(format!("a slot of {slot} beyond 64 bits")))
}

/// `str(date)`.
fn date_text(date: &Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

fn same_date(a: &Date, b: &Date) -> bool {
    (a.year, a.month, a.day) == (b.year, b.month, b.day)
}

fn date_key(date: &Date) -> (i64, u32, u32) {
    (date.year, date.month, date.day)
}

/// `float(i)` of an index.
#[allow(clippy::cast_precision_loss)]
fn float(i: i64) -> f64 {
    i as f64
}

// ---------------------------------------------------------------- the run profile

/// `resample_power_to_slot_energy(power_w, input_interval_seconds, slot_interval_seconds)`:
/// a piecewise-constant power profile as the energy of each slot [Wh].
///
/// # Errors
///
/// The `ValueError`s of the reference for an interval that is not finite and positive and
/// for an empty profile or a value that is not finite and non-negative; the errors of
/// `np.zeros` and numpy's `IndexError` for a slot beyond the array.
pub fn resample_power_to_slot_energy(
    power_w: &[f64],
    input_interval_seconds: f64,
    slot_interval_seconds: f64,
) -> Result<Vec<f64>> {
    if !input_interval_seconds.is_finite() || input_interval_seconds <= 0.0 {
        return Err(value_error("Input interval must be finite and positive."));
    }
    if !slot_interval_seconds.is_finite() || slot_interval_seconds <= 0.0 {
        return Err(value_error("Slot interval must be finite and positive."));
    }
    if power_w.is_empty() || power_w.iter().any(|&p| !p.is_finite() || p < 0.0) {
        return Err(value_error(
            "Power profile must contain finite non-negative values.",
        ));
    }
    let count = i64::try_from(power_w.len()).unwrap_or(i64::MAX);
    let total_seconds = float(count) * input_interval_seconds;
    // `int(np.ceil(...))`: a Python int of any size, which `np.zeros` checks.
    let n_slots = Int::ceil_f64(total_seconds / slot_interval_seconds - 1e-9)?;
    let mut out = zeros(&n_slots.max(Int::zero()))?;
    let one = Int::from(1_i64);
    for (i, &power) in power_w.iter().enumerate() {
        if power == 0.0 {
            continue;
        }
        let i = i64::try_from(i).unwrap_or(i64::MAX);
        let seg_start = float(i) * input_interval_seconds;
        let seg_end = seg_start + input_interval_seconds;
        let floor_div = |a: f64| {
            py::floor_div(a, slot_interval_seconds)
                .map_err(|e| PyError::new(Kind::ZeroDivisionError, e.to_string()))
        };
        let first = Int::trunc_f64(floor_div(seg_start)?)?;
        let last = Int::trunc_f64(floor_div(seg_end - 1e-9)?)?;
        // `range(first, last + 1)`: from 0 to about `n_slots`, which `np.zeros` allocated.
        let mut j = first;
        while j <= last {
            let slot_start = j.to_f64()? * slot_interval_seconds;
            let slot_end = slot_start + slot_interval_seconds;
            let overlap = py::min(seg_end, slot_end) - py::max(seg_start, slot_start);
            if overlap > 0.0 {
                let at = position(&j, out.len())?;
                out[at] += power * overlap / 3600.0;
            }
            j = j.add(&one);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- ApplianceTimes

/// `ApplianceTimes`: run profile, run in progress and allowed start slots of one household
/// appliance.
#[derive(Clone, Debug)]
pub struct ApplianceTimes<'a, S: ApplianceSettings + ?Sized> {
    /// `settings`.
    pub settings: &'a S,
    /// `device_id`.
    pub device_id: String,
    /// `slot_duration_h`.
    pub slot_duration_h: f64,
    /// `slot_seconds`: `slot_duration_h * 3600`.
    pub slot_seconds: f64,
    /// `total_slots`.
    pub total_slots: i64,
    /// `schedule_mode`.
    pub schedule_mode: ScheduleMode,
    /// `earliest_start_datetime`.
    pub earliest_start_datetime: Option<DateTime>,
    /// `deadline_datetime`, `None` with `ignore_deadline`.
    pub deadline_datetime: Option<DateTime>,
    /// `deadline_policy`.
    pub deadline_policy: DeadlinePolicy,
    /// `deadline_relaxed`: set by [`ApplianceTimes::allowed_start_slots`].
    pub deadline_relaxed: bool,
    /// `num_cycles`: `effective_num_cycles` of the settings.
    pub num_cycles: Int,
    /// `min_cycle_gap_h`, 0 with `ignore_gap`.
    pub min_cycle_gap_h: Int,
    /// `completed_cycles`.
    pub completed_cycles: Int,
    /// `run_started`.
    pub run_started: Option<DateTime>,
    /// `run_energy_wh`: the energy of each slot of a run [Wh].
    pub run_energy_wh: Vec<f64>,
    /// `run_slots`.
    pub run_slots: i64,
    /// `run_power_w`.
    pub run_power_w: Vec<f64>,
    /// `run_power_interval_seconds`.
    pub run_power_interval_seconds: f64,
    /// `run_duration_seconds`.
    pub run_duration_seconds: f64,
    /// `pinned_load`: the load of the run in progress [Wh per slot].
    pub pinned_load: Vec<f64>,
    /// `pinned_end_slot`.
    pub pinned_end_slot: Int,
    /// `pinned_start_datetime`.
    pub pinned_start_datetime: Option<DateTime>,
    /// `pinned_end_datetime`.
    pub pinned_end_datetime: Option<DateTime>,
    /// `pinned_run_date`.
    pub pinned_run_date: Option<Date>,
    /// `reported_starts`: all run starts reported for the planning day.
    pub reported_starts: Vec<DateTime>,
    /// `reported_ends`: the items of the dict of the ends by start (time stamps), see
    /// [`crate::appliancehistory::run_ends`].
    pub reported_ends: Vec<(f64, f64)>,
    /// `none_completed_until`.
    pub none_completed_until: Option<f64>,
    /// `planning_time`.
    pub planning_time: Option<DateTime>,
}

/// The run profile of `_build_run_profile`.
struct RunProfile {
    energy: Vec<f64>,
    power: Vec<f64>,
    interval: f64,
}

impl<'a, S: ApplianceSettings + ?Sized> ApplianceTimes<'a, S> {
    /// `ApplianceTimes(settings, slot_duration_h, total_slots, completed_cycles=...,
    /// run_started=..., ignore_deadline=..., ignore_gap=...)`.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the reference, the errors of the settings, of
    /// [`resample_power_to_slot_energy`] and of `np.zeros(total_slots)`.
    pub fn new(
        settings: &'a S,
        slot_duration_h: f64,
        total_slots: i64,
        completed_cycles: Int,
        run_started: Option<DateTime>,
        ignore_deadline: bool,
        ignore_gap: bool,
    ) -> Result<Self> {
        let moments = [
            settings.earliest_start_datetime(),
            settings.deadline_datetime(),
            run_started.as_ref(),
        ];
        moments.into_iter().flatten().try_for_each(check_moment)?;
        if !slot_duration_h.is_finite() || slot_duration_h <= 0.0 {
            return Err(value_error("Slot duration must be finite and positive."));
        }
        let slot_seconds = slot_duration_h * 3600.0;
        let num_cycles = settings.effective_num_cycles()?;
        if completed_cycles > num_cycles {
            return Err(value_error("completed_cycles must not exceed num_cycles."));
        }
        let profile = Self::build_run_profile(settings, slot_seconds)?;
        let pinned_load = zeros(&Int::from(total_slots))?;
        let run_slots = i64::try_from(profile.energy.len()).unwrap_or(i64::MAX);
        let count = i64::try_from(profile.power.len()).unwrap_or(i64::MAX);
        Ok(Self {
            settings,
            device_id: settings.device_id().to_owned(),
            slot_duration_h,
            slot_seconds,
            total_slots,
            schedule_mode: settings.schedule_mode(),
            earliest_start_datetime: settings.earliest_start_datetime().cloned(),
            deadline_datetime: if ignore_deadline {
                None
            } else {
                settings.deadline_datetime().cloned()
            },
            deadline_policy: settings.deadline_policy(),
            deadline_relaxed: false,
            num_cycles,
            min_cycle_gap_h: if ignore_gap {
                Int::zero()
            } else {
                settings.min_cycle_gap_h()
            },
            completed_cycles,
            run_started,
            run_energy_wh: profile.energy,
            run_slots,
            run_duration_seconds: float(count) * profile.interval,
            run_power_w: profile.power,
            run_power_interval_seconds: profile.interval,
            pinned_load,
            pinned_end_slot: Int::zero(),
            pinned_start_datetime: None,
            pinned_end_datetime: None,
            pinned_run_date: None,
            reported_starts: Vec::new(),
            reported_ends: Vec::new(),
            none_completed_until: None,
            planning_time: None,
        })
    }

    /// `_build_run_profile()`: the energy of each slot of a single complete run.
    fn build_run_profile(settings: &S, slot_seconds: f64) -> Result<RunProfile> {
        let (power, interval) = if let Some(power) = settings.load_profile_power_w() {
            // `settings.load_profile_interval_seconds or self.slot_seconds`.
            let interval = match settings.load_profile_interval_seconds() {
                Some(seconds) if !seconds.is_zero() => seconds.to_f64()?,
                _ => slot_seconds,
            };
            (power.to_vec(), interval)
        } else {
            let (Some(duration_h), Some(consumption_wh)) =
                (settings.duration_h(), settings.consumption_wh())
            else {
                return Err(value_error(
                    "Flat appliance load requires duration and consumption.",
                ));
            };
            let power = consumption_wh.true_div(duration_h)?;
            // `float(duration_h * 3600)`: Rust converts an i128 to the nearest float, ties
            // to even, as Python converts an int.
            #[allow(clippy::cast_precision_loss)]
            let interval = (i128::from(duration_h) * 3600) as f64;
            (vec![power], interval)
        };
        let energy = resample_power_to_slot_energy(&power, interval, slot_seconds)?;
        Ok(RunProfile {
            energy,
            power,
            interval,
        })
    }

    /// `_cycle_windows(cycle)`: the windows of a cycle by its position among the distinct
    /// indices `int(window.value)`, 0 for the lowest; empty if it has none
    /// (`CycleTimeWindowSequence.cycle_windows`). `int` raises for an infinite value.
    fn cycle_windows(&self, cycle: &Int) -> Result<Vec<&'a TimeWindow>> {
        let mut windows = Vec::new();
        for window in self.settings.cycle_time_windows().unwrap_or(&[]) {
            if let Some(value) = window.value {
                windows.push((Int::trunc_f64(value)?, &window.window));
            }
        }
        let indices: BTreeSet<&Int> = windows.iter().map(|(index, _)| index).collect();
        let index = cycle
            .to_i64()
            .and_then(|cycle| usize::try_from(cycle).ok())
            .and_then(|cycle| indices.into_iter().nth(cycle).cloned());
        Ok(windows
            .iter()
            .filter(|(value, _)| Some(value) == index.as_ref())
            .map(|&(_, window)| window)
            .collect())
    }

    /// `order_mask(start, whole_run=...)`: the cycles whose windows contain the run, or
    /// only its start (one second), as a bit set.
    ///
    /// # Errors
    ///
    /// The errors of `to_duration`, of the windows and of the date-time arithmetic.
    pub fn order_mask(&self, start: &DateTime, whole_run: bool) -> Result<Mask> {
        self.check_fields(&[start])?;
        let duration = if whole_run {
            duration_text(self.run_duration_seconds)?
        } else {
            duration_of(Input::Str("1 seconds".to_owned()))?
        };
        if let Some(shared) = self.settings.time_windows() {
            let shared: Vec<&TimeWindow> = shared.iter().collect();
            if !windows_allow_run(&shared, start, &duration, false)? {
                return Ok(Mask::zero());
            }
        }
        let mut mask = Mask::zero();
        // A Python int: only the bits that are set are kept.
        let mut cycle = Int::zero();
        while cycle < self.num_cycles {
            let windows = self.cycle_windows(&cycle)?;
            if windows.is_empty() || windows_allow_run(&windows, start, &duration, true)? {
                match cycle.to_i64() {
                    Some(cycle) => mask.or_shift(cycle)?,
                    None => mask = mask.or(&Mask::shift_one(&cycle)?),
                }
            }
            cycle = cycle.add(&Int::from(1_i64));
        }
        Ok(mask)
    }

    /// `order_masks(start)`: the orders a run may have served, by its whole run, its start,
    /// or any part (each minute of it).
    ///
    /// # Errors
    ///
    /// The errors of [`ApplianceTimes::order_mask`].
    pub fn order_masks(&self, start: &DateTime) -> Result<BTreeSet<Mask>> {
        self.check_fields(&[start])?;
        let mut touched = Mask::zero();
        let mut offset = 0.0;
        while offset < self.run_duration_seconds {
            touched = touched.or(&self.order_mask(&add_seconds(start, offset)?, false)?);
            offset += 60.0;
        }
        let whole_run = self.order_mask(start, true)?;
        let begin = self.order_mask(start, false)?;
        Ok(BTreeSet::from([whole_run, begin, touched]))
    }

    /// `open_orders(now)`: what is known of the runs of the planning day: the masks of each
    /// run with a reported start (and of the run that may have begun on the day before),
    /// the number of further runs, the masks these may have, and how many runs are left.
    ///
    /// # Errors
    ///
    /// The errors of the masks and of the date-time arithmetic.
    #[allow(clippy::type_complexity)]
    pub fn open_orders(
        &self,
        now: &DateTime,
    ) -> Result<(Vec<BTreeSet<Mask>>, Int, BTreeSet<Mask>, Int)> {
        self.check_fields(&[now])?;
        let day = now.date();
        let midnight = start_of_day(now)?;
        let once = self.schedule_mode == ScheduleMode::Once;
        // `{start.timestamp(): start for start in ...}`: one entry per time stamp, the last
        // start in the place of the first.
        let mut starts: Vec<(f64, DateTime)> = Vec::new();
        let mut put = |key: f64, start: &DateTime| match starts.iter_mut().find(|(k, _)| *k == key)
        {
            Some(entry) => entry.1 = start.clone(),
            None => starts.push((key, start.clone())),
        };
        for start in &self.reported_starts {
            if same_date(&start.date(), &day) || (once && self.reached(start, &midnight)?) {
                put(start.timestamp()?, start);
            }
        }
        let running = self.run_in_progress()
            && (once
                || self
                    .pinned_run_date
                    .as_ref()
                    .is_some_and(|d| same_date(d, &day)));
        if running && let Some(pinned) = &self.pinned_start_datetime {
            put(pinned.timestamp()?, pinned);
        }
        let reported = Int::from(starts.len());
        let mut unknown = Int::zero().max(
            self.completed_cycles
                .add(&Int::from(running))
                .sub(&reported),
        );
        let run_seconds = self.run_duration_seconds;
        let step = py::min(self.slot_seconds, 900.0);
        let mut possible = BTreeSet::from([Mask::zero()]);
        let samples_meet = py::modulo(step, 60.0).unwrap_or(f64::NAN) == 0.0;
        let mut fast = None;
        let mut known = Vec::with_capacity(starts.len());
        if (0.0 < run_seconds && run_seconds < 86400.0) || (run_seconds > 0.0 && samples_meet) {
            let shared = self.settings.time_windows();
            // One list of windows is kept for every cycle.
            let mut cycles = Vec::new();
            let mut cycle = Int::zero();
            while cycle < self.num_cycles {
                if cycles.len() == CYCLE_BOUND {
                    return Err(too_many_cycles(&self.num_cycles));
                }
                let windows: Vec<TimeWindow> =
                    self.cycle_windows(&cycle)?.into_iter().cloned().collect();
                push(&mut cycles, windows, "the windows of each cycle")?;
                cycle = cycle.add(&Int::from(1_i64));
            }
            let mut masks = OrderMasks::new(shared, &cycles, run_seconds)?;
            for (_, start) in &starts {
                known.push(masks.of_run(start)?);
            }
            fast = Some(masks);
        } else {
            for (_, start) in &starts {
                known.push(self.order_masks(start)?);
            }
        }
        let left = self.num_cycles.sub(&reported).sub(&unknown);
        // Without a run left, no order is planned today, whatever these runs have served.
        if !unknown.is_zero() && (left > Int::zero() || (fast.is_some() && run_seconds < 86400.0)) {
            possible.extend(self.masks_of_starts(fast.as_mut(), &midnight, now, step)?);
            if once && !self.none_before(&midnight)? {
                let mut back = run_seconds;
                if run_seconds >= 86400.0 {
                    back = py::floor_div(back, step).unwrap_or(f64::NAN) * step;
                }
                let first = shift(
                    &midnight,
                    &Units {
                        seconds: Num::Float(back),
                        ..Units::default()
                    },
                    false,
                )?;
                let before = self.masks_of_starts(fast.as_mut(), &first, &midnight, step)?;
                if !before.is_subset(&possible) {
                    known.push(possible.union(&before).cloned().collect());
                    unknown = unknown.sub(&Int::from(1_i64));
                }
            }
        }
        Ok((known, unknown, possible, left))
    }

    /// `_masks_of_starts(fast, first, last, step)`: the masks of the runs that may have
    /// started from the first to the last moment.
    fn masks_of_starts(
        &self,
        fast: Option<&mut OrderMasks>,
        first: &DateTime,
        last: &DateTime,
        step: f64,
    ) -> Result<BTreeSet<Mask>> {
        if let Some(fast) = fast {
            if self.run_duration_seconds < 86400.0 {
                return Ok(fast.of_past(first, last)?);
            }
            let minutes = Int::round_f64(step / 60.0)?;
            return Ok(fast.of_samples(first, last, &minutes)?);
        }
        let mut masks = BTreeSet::new();
        let mut moment = first.clone();
        while moment.timestamp()? <= last.timestamp()? {
            masks.extend(self.order_masks(&moment)?);
            moment = add_seconds(&moment, step)?;
        }
        Ok(masks)
    }

    /// `_none_before(midnight)`: whether no run of the day can have begun before midnight.
    fn none_before(&self, midnight: &DateTime) -> Result<bool> {
        let latest_end = midnight.timestamp()? + STALE_RUN_FACTOR * self.run_duration_seconds;
        Ok(self
            .none_completed_until
            .is_some_and(|until| until >= latest_end))
    }

    /// `_reached(start, moment)`: whether a reported run ended at the moment or later.
    fn reached(&self, start: &DateTime, moment: &DateTime) -> Result<bool> {
        let key = start.timestamp()?;
        let end = match self.reported_ends.iter().find(|(k, _)| *k == key) {
            Some(&(_, end)) => end,
            None => key + self.run_duration_seconds,
        };
        Ok(end >= moment.timestamp()?)
    }

    /// The date-times of the public fields and of the arguments are those of Python values
    /// ([`check_moment`]); the reference cannot hold others.
    fn check_fields(&self, arguments: &[&DateTime]) -> Result<()> {
        let fields = [
            self.earliest_start_datetime.as_ref(),
            self.deadline_datetime.as_ref(),
            self.run_started.as_ref(),
            self.pinned_start_datetime.as_ref(),
            self.pinned_end_datetime.as_ref(),
            self.planning_time.as_ref(),
        ];
        fields
            .into_iter()
            .flatten()
            .chain(&self.reported_starts)
            .chain(arguments.iter().copied())
            .try_for_each(check_moment)?;
        if let Some(date) = &self.pinned_run_date {
            check_day(date)?;
        }
        Ok(())
    }

    /// `run_in_progress`: whether a run in progress is pinned.
    #[must_use]
    pub fn run_in_progress(&self) -> bool {
        self.pinned_start_datetime.is_some()
    }

    /// `math.ceil(self.min_cycle_gap_h / self.slot_duration_h)`: the int is converted to
    /// a float first (`int / float`).
    fn gap_slots(&self) -> Result<Int> {
        Ok(Int::ceil_f64(
            self.min_cycle_gap_h.to_f64()? / self.slot_duration_h,
        )?)
    }

    /// `separation(slot0)`: the distance between the starts of two consecutive cycles.
    ///
    /// # Errors
    ///
    /// The `OverflowError` of a gap beyond the floats (`int too large to convert to
    /// float`) or of a gap of infinitely many slots (`math.ceil(inf)`), and the errors of
    /// the date-time arithmetic.
    pub fn separation(&self, slot0: &DateTime) -> Result<RunSeparation> {
        self.check_fields(&[slot0])?;
        let slots = Int::from(self.run_slots).add(&self.gap_slots()?);
        let mut after_now = slots.clone();
        if self.starts_within_slot(slot0)? && !self.within_start_grace(slot0)? {
            let end = self.run_end_datetime(0, slot0)?.timestamp()? - slot0.timestamp()?;
            let free = end + self.min_cycle_gap_h.mul(&Int::from(3600_i64)).to_f64()?;
            after_now = after_now.max(Int::ceil_f64(free / self.slot_seconds - 1e-9)?);
        }
        Ok(RunSeparation { slots, after_now })
    }

    /// `_starts_within_slot(slot0)`: whether the planning time, a possible start, lies
    /// within slot 0.
    fn starts_within_slot(&self, slot0: &DateTime) -> Result<bool> {
        let Some(now) = &self.planning_time else {
            return Ok(false);
        };
        let (origin, at) = (slot0.timestamp()?, now.timestamp()?);
        Ok(origin < at && at < origin + self.slot_seconds)
    }

    /// `pin_run_in_progress(slot0, observation)`: fix the remainder of the run in progress
    /// as load from now on.
    ///
    /// # Errors
    ///
    /// The `ValueError` of a slot origin without a time zone, the errors of the date-time
    /// arithmetic and numpy's `IndexError`. `DoesNotReturn` where the reference pins for
    /// ever: a part that ends where it starts (`segment_start // slot_seconds` gives the slot
    /// that ends there, as for 14 slots of 1/7 h and a run of 2 h from the slot origin) leaves
    /// the segment start unchanged, so every later pass of the loop computes the same part.
    pub fn pin_run_in_progress(&mut self, slot0: &DateTime, observation: &DateTime) -> Result<()> {
        self.check_fields(&[slot0, observation])?;
        self.planning_time = Some(observation.clone());
        self.pinned_load = zeros(&Int::from(self.total_slots))?;
        self.pinned_end_slot = Int::zero();
        self.pinned_start_datetime = None;
        self.pinned_end_datetime = None;
        self.pinned_run_date = None;
        let Some(started) = self.run_started.clone() else {
            return Ok(());
        };
        if self.total_slots <= 0 {
            return Ok(());
        }
        let zone = slot_zone(slot0)?;
        let started = in_zone(&started, &zone)?;
        let now = in_zone(observation, &zone)?;
        let elapsed = seconds_between(&now, &started)?;
        if elapsed < 0.0 || elapsed > STALE_RUN_FACTOR * self.run_duration_seconds {
            eos_log::error!(
                MODULE,
                "Home appliance '{}': run start {} is not plausible at {} (run duration {} s); \
                 planned as not running.",
                self.device_id,
                started.str()?,
                now.str()?,
                float_repr(self.run_duration_seconds)
            );
            return Ok(());
        }
        let slot_seconds = self.slot_seconds;
        let now_offset = seconds_between(&now, slot0)?;
        let start_offset = seconds_between(&started, slot0)?;
        let end_offset = start_offset + self.run_duration_seconds;
        let interval = self.run_power_interval_seconds;
        for (index, &power) in self.run_power_w.iter().enumerate() {
            let index = float(i64::try_from(index).unwrap_or(i64::MAX));
            let mut segment_start = py::max(start_offset + index * interval, now_offset);
            let segment_end = start_offset + (index + 1.0) * interval;
            while power > 0.0 && segment_start < segment_end {
                // `slot_seconds` is a public attribute: 0 raises the reference's error.
                let slot = Int::trunc_f64(
                    py::floor_div(segment_start, slot_seconds)
                        .map_err(|e| PyError::new(Kind::ZeroDivisionError, e.to_string()))?,
                )?;
                if slot >= Int::from(self.total_slots) {
                    break;
                }
                let next = slot.add(&Int::from(1_i64)).to_f64()?;
                let part_end = py::min(segment_end, next * slot_seconds);
                let at = position(&slot, self.pinned_load.len())?;
                self.pinned_load[at] += power * (part_end - segment_start) / 3600.0;
                // The loop depends on `segment_start` alone: if it stays, the reference
                // repeats this pass for ever (`pinned_load` grows by zero each time).
                if part_end == segment_start {
                    return Err(PyError::new(
                        Kind::DoesNotReturn,
                        format!(
                            "pin_run_in_progress loops for ever: the part of slot {slot} that \
                             starts at {} s ends there",
                            float_repr(segment_start)
                        ),
                    )
                    .into());
                }
                segment_start = part_end;
            }
        }
        self.pinned_end_slot = Int::from(self.total_slots)
            .min(Int::from(1_i64).max(Int::ceil_f64(end_offset / slot_seconds - 1e-9)?));
        let end = add_seconds(&started, self.run_duration_seconds)?;
        // `max(end, now)`: `now` only if it is later.
        let pinned_end = if now.py_cmp(&end)? == std::cmp::Ordering::Greater {
            now
        } else {
            end
        };
        self.pinned_run_date = Some(in_zone(&started, &zone)?.date());
        if elapsed >= self.run_duration_seconds {
            eos_log::info!(
                MODULE,
                "Home appliance '{}': run started {} is past its duration of {} s and still \
                 running; kept until the device reports it finished.",
                self.device_id,
                started.str()?,
                float_repr(self.run_duration_seconds)
            );
        }
        self.pinned_start_datetime = Some(started);
        self.pinned_end_datetime = Some(pinned_end);
        Ok(())
    }

    /// `next_cycle_earliest_slot()`: earliest slot for the next cycle, after a pinned run
    /// and its gap.
    ///
    /// # Errors
    ///
    /// The errors of the gap in slots, see [`ApplianceTimes::separation`].
    pub fn next_cycle_earliest_slot(&self) -> Result<Int> {
        if !self.run_in_progress() {
            return Ok(Int::zero());
        }
        Ok(self.pinned_end_slot.add(&self.gap_slots()?))
    }

    /// `completed_cycles_on(first_date)`: cycles counted as done on the first planning
    /// day, including a run in progress.
    #[must_use]
    pub fn completed_cycles_on(&self, first_date: &Date) -> Int {
        let pinned = self.run_in_progress()
            && (self.schedule_mode == ScheduleMode::Once
                || self
                    .pinned_run_date
                    .as_ref()
                    .is_some_and(|d| same_date(d, first_date)));
        self.num_cycles
            .clone()
            .min(self.completed_cycles.add(&Int::from(pinned)))
    }

    /// `_slot_offset(moment, slot0, round_up=...)`: an absolute moment as a slot index
    /// relative to slot 0.
    fn slot_offset(&self, moment: &DateTime, slot0: &DateTime, round_up: bool) -> Result<Int> {
        let zone = slot_zone(slot0)?;
        let seconds = seconds_between(&in_zone(moment, &zone)?, slot0)?;
        let exact = seconds / self.slot_seconds;
        Ok(if round_up {
            Int::ceil_f64(exact - 1e-9)?
        } else {
            Int::floor_f64(exact + 1e-9)?
        })
    }

    /// `allowed_start_slots(slot0=..., earliest_slot=..., horizon_end_slot=...,
    /// cycle_index=...)`: the sorted start slots at which a full run is allowed.
    ///
    /// When a deadline leaves no start and the policy is BEST_EFFORT, the deadline is
    /// dropped and only the earliest start is offered (with several cycles all of them),
    /// and `deadline_relaxed` is set.
    ///
    /// # Errors
    ///
    /// The errors of the windows, of `to_duration` and of the date-time arithmetic; the
    /// `ValueError` of a cycle index outside the cycles.
    pub fn allowed_start_slots(
        &mut self,
        slot0: &DateTime,
        earliest_slot: &Int,
        horizon_end_slot: i64,
        cycle_index: Option<&Int>,
    ) -> Result<Vec<i64>> {
        self.deadline_relaxed = false;
        let horizon_end_slot = Int::from(horizon_end_slot);
        let allowed = self.allowed_slots(
            slot0,
            earliest_slot,
            &horizon_end_slot,
            cycle_index,
            true,
            None,
        )?;
        if !allowed.is_empty()
            || self.deadline_datetime.is_none()
            || self.deadline_policy == DeadlinePolicy::Strict
        {
            return Ok(allowed);
        }
        let relaxed = self.allowed_slots(
            slot0,
            earliest_slot,
            &horizon_end_slot,
            cycle_index,
            false,
            None,
        )?;
        let Some(&first) = relaxed.first() else {
            return Ok(relaxed);
        };
        self.deadline_relaxed = true;
        let run_end = self.run_end_datetime(first, slot0)?;
        if let Some(deadline) = &self.deadline_datetime {
            eos_log::warning!(
                MODULE,
                "Home appliance '{}': deadline {} can not be met - running as early as \
                 possible instead (BEST_EFFORT). Run ends {}.",
                self.device_id,
                deadline.str()?,
                run_end.str()?
            );
        }
        Ok(if self.num_cycles == Int::from(1_i64) {
            vec![first]
        } else {
            relaxed
        })
    }

    /// `open_start_slots(...)`: the start slots at which a run of one slot would be
    /// allowed, without the deadline, leaving room for the full run before the horizon end.
    ///
    /// # Errors
    ///
    /// As [`ApplianceTimes::allowed_start_slots`].
    pub fn open_start_slots(
        &self,
        slot0: &DateTime,
        earliest_slot: &Int,
        horizon_end_slot: i64,
        cycle_index: &Int,
    ) -> Result<Vec<i64>> {
        let end =
            i128::from(horizon_end_slot.min(self.total_slots)) - i128::from(self.run_slots) + 1;
        self.allowed_slots(
            slot0,
            earliest_slot,
            &Int::from(end),
            Some(cycle_index),
            false,
            Some(1),
        )
    }

    /// `_allowed_start_slots(...)`: the allowed start slots for one set of constraints;
    /// `run_slots` replaces the length of the run.
    fn allowed_slots(
        &self,
        slot0: &DateTime,
        earliest_slot: &Int,
        horizon_end_slot: &Int,
        cycle_index: Option<&Int>,
        apply_deadline: bool,
        run_slots: Option<i64>,
    ) -> Result<Vec<i64>> {
        self.check_fields(&[slot0])?;
        let mut duration_seconds = self.run_duration_seconds;
        let run_slots = match run_slots {
            None => self.run_slots,
            Some(slots) => {
                // The open-window probe asks about at most one slot of the actual run.
                duration_seconds = py::min(duration_seconds, float(slots) * self.slot_seconds);
                slots
            }
        };
        if run_slots <= 0 {
            return Ok(Vec::new());
        }
        let mut first_start = earliest_slot.clone().max(Int::zero());
        let now = self.planning_time.as_ref();
        if let Some(now) = now
            && !self.within_start_grace(slot0)?
        {
            first_start = first_start.max(self.slot_offset(now, slot0, true)?);
        }
        if let Some(earliest) = &self.earliest_start_datetime {
            first_start = first_start.max(self.slot_offset(earliest, slot0, true)?);
        }
        let end = horizon_end_slot.clone().min(Int::from(self.total_slots));
        let mut last_start = end.sub(&Int::from(run_slots));
        if apply_deadline && let Some(deadline) = &self.deadline_datetime {
            let latest = deadline.timestamp()? - duration_seconds - slot0.timestamp()?;
            last_start = last_start.min(Int::floor_f64(latest / self.slot_seconds + 1e-9)?);
        }
        let immediate = match now {
            None => false,
            Some(now) => {
                // The run starts now, not with slot 0: it must end within the horizon.
                self.starts_within_slot(slot0)?
                    && *earliest_slot <= Int::zero()
                    && now.timestamp()? - slot0.timestamp()? + duration_seconds
                        <= end.to_f64()? * self.slot_seconds + 1e-6
                    && match &self.earliest_start_datetime {
                        None => true,
                        Some(earliest) => earliest.timestamp()? <= now.timestamp()?,
                    }
                    && (!apply_deadline
                        || match &self.deadline_datetime {
                            None => true,
                            Some(deadline) => {
                                now.timestamp()? + self.run_duration_seconds
                                    <= deadline.timestamp()?
                            }
                        })
            }
        };
        if last_start < first_start && !immediate {
            return Ok(Vec::new());
        }
        if let Some(cycle) = cycle_index
            && !(Int::zero() <= *cycle && *cycle < self.num_cycles)
        {
            return Err(value_error(
                "Cycle index is outside the configured cycle range.",
            ));
        }
        let cycle_windows = match cycle_index {
            None => Vec::new(),
            Some(cycle) => self.cycle_windows(cycle)?,
        };
        let shared: Option<Vec<&TimeWindow>> =
            self.settings.time_windows().map(|w| w.iter().collect());
        let windows_allow = |start: &DateTime, duration: &Duration| -> Result<bool> {
            if let Some(shared) = &shared
                && !windows_allow_run(shared, start, duration, false)?
            {
                return Ok(false);
            }
            Ok(cycle_windows.is_empty()
                || windows_allow_run(&cycle_windows, start, duration, true)?)
        };
        let mut allowed = Vec::new();
        if immediate
            && let Some(now) = now
            && windows_allow(now, &duration_of(Input::Float(duration_seconds))?)?
        {
            allowed.push(0);
        }
        let run_duration = duration_text(duration_seconds)?;
        if first_start <= last_start {
            // From 0 on and below `total_slots` (a run has at least one slot): ints of 64
            // bits.
            let (first, last) = (slot_index(&first_start)?, slot_index(&last_start)?);
            for slot in first..=last {
                if slot == 0 && !allowed.is_empty() {
                    continue;
                }
                let start = add_seconds(slot0, float(slot) * self.slot_seconds)?;
                if windows_allow(&start, &run_duration)? {
                    allowed.push(slot);
                }
            }
        }
        Ok(allowed)
    }

    /// `_within_start_grace(slot0)`: whether the planning lies in the first
    /// `START_GRACE_SECONDS` of slot 0.
    fn within_start_grace(&self, slot0: &DateTime) -> Result<bool> {
        let Some(now) = &self.planning_time else {
            return Ok(false);
        };
        let elapsed = now.timestamp()? - slot0.timestamp()?;
        Ok(0.0 <= elapsed && elapsed <= py::min(START_GRACE_SECONDS, self.slot_seconds))
    }

    /// `run_end_datetime(start_slot, slot0)`: the moment at which a run started at
    /// `start_slot` finishes; a run in slot 0 starts at the planning time if that lies
    /// within the slot.
    ///
    /// # Errors
    ///
    /// The errors of the date-time arithmetic.
    pub fn run_end_datetime(&self, start_slot: i64, slot0: &DateTime) -> Result<DateTime> {
        self.check_fields(&[slot0])?;
        if start_slot == 0
            && let Some(planning) = &self.planning_time
            && self.starts_within_slot(slot0)?
        {
            return Ok(add_seconds(planning, self.run_duration_seconds)?);
        }
        Ok(add_seconds(
            slot0,
            float(start_slot) * self.slot_seconds + self.run_duration_seconds,
        )?)
    }

    /// `deadline_missed(starts, slot0)`: whether the scheduled runs violate the deadline;
    /// no run at all counts as missed.
    ///
    /// # Errors
    ///
    /// The `ValueError` of a slot origin without a time zone and the errors of the
    /// date-time arithmetic.
    pub fn deadline_missed(&self, starts: &[i64], slot0: &DateTime) -> Result<bool> {
        self.check_fields(&[slot0])?;
        let Some(deadline) = &self.deadline_datetime else {
            return Ok(false);
        };
        let zone = slot_zone(slot0)?;
        let mut ends = Vec::with_capacity(starts.len() + 1);
        for &start in starts {
            ends.push(if start == 0 && self.within_start_grace(slot0)? {
                add_seconds(slot0, self.run_duration_seconds)?
            } else {
                self.run_end_datetime(start, slot0)?
            });
        }
        if let Some(end) = &self.pinned_end_datetime {
            ends.push(end.clone());
        }
        if ends.is_empty() {
            return Ok(true);
        }
        let deadline = in_zone(deadline, &zone)?;
        for end in &ends {
            if compare_datetimes(end, &deadline, &Input::None)?.gt() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// `ApplianceTimes._windows_allow_run(windows, start, duration, merge=...)`: whether the
/// windows cover the run, including windows anchored on previous local dates.
///
/// Shared windows (`merge` false) need one opening that covers the run; the windows of a
/// cycle may cover it together. Offsets from the run start are compared.
///
/// # Errors
///
/// `AttributeError` for a `datetime.datetime` with windows; the errors of the windows and
/// of the date-time arithmetic.
pub fn windows_allow_run(
    windows: &[&TimeWindow],
    start: &DateTime,
    duration: &Duration,
    merge: bool,
) -> Result<bool> {
    check_moment(start)?;
    check_span(duration)?;
    let mut intervals: Vec<(f64, f64)> = Vec::new();
    let run_end = plus(start, duration)?;
    let run_seconds = seconds_between(&run_end, start)?;
    // Noon is never skipped, so each day back has the right date. A `datetime.datetime`
    // has no `subtract`: its noon is never used.
    let noon = if start.class == DtClass::Stdlib {
        start.clone()
    } else {
        start.p_replace(&Replace {
            hour: Some(12),
            minute: Some(0),
            second: Some(0),
            microsecond: Some(0),
            ..Replace::default()
        })?
    };
    for window in windows {
        let one = Int::from(1_i64);
        let days_back = Int::ceil_f64(window.duration.total_seconds() / 86400.0)?.add(&one);
        let mut offset = Int::zero();
        while offset <= days_back {
            let days = offset
                .to_i64()
                .ok_or_else(|| PyError::overflow("Python int too large to convert to C int"))?;
            offset = offset.add(&one);
            let anchor = shift(
                &noon,
                &Units {
                    days: Num::Int(days),
                    ..Units::default()
                },
                false,
            )?;
            if !opens_on(window, &anchor) {
                continue;
            }
            let (opening, closing) = window.window_start_end(&anchor)?;
            let opening_offset = seconds_between(&opening, start)?;
            let closing_offset = seconds_between(&closing, start)?;
            if opening_offset <= 0.0 && run_seconds <= closing_offset {
                return Ok(true);
            }
            if merge && opening_offset < run_seconds && closing_offset > 0.0 {
                intervals.push((opening_offset, closing_offset));
            }
        }
    }
    // The offsets are finite: the order is total.
    intervals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut covered_until = 0.0;
    for (opening_offset, closing_offset) in intervals {
        if opening_offset > covered_until {
            break;
        }
        covered_until = py::max(covered_until, closing_offset);
        if covered_until >= run_seconds {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------- planning

/// `ApplianceRun`: one run an appliance still has to make within the horizon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplianceRun {
    /// `cycle`: configured cycle index, a Python int.
    pub cycle: Int,
    /// `date`: local date of the run (daily appliances), `None` for a once appliance.
    pub date: Option<Date>,
    /// `allowed_starts`: allowed start slots, ascending, never empty.
    pub allowed_starts: Vec<i64>,
    /// `deadline_relaxed`.
    pub deadline_relaxed: bool,
}

/// The `IndexError` of `allowed_starts[0]` or `[-1]` of a run without starts (a tuple).
fn no_start() -> PyError {
    PyError::new(Kind::IndexError, "tuple index out of range")
}

impl ApplianceRun {
    /// `allowed_starts[0]`. The runs of `plan_appliance` always have a start; a caller of
    /// the public functions may build one without.
    fn first(&self) -> Result<i64> {
        self.allowed_starts
            .first()
            .copied()
            .ok_or_else(|| no_start().into())
    }

    /// `allowed_starts[-1]`.
    fn last(&self) -> Result<i64> {
        self.allowed_starts
            .last()
            .copied()
            .ok_or_else(|| no_start().into())
    }
}

/// `sorted(runs, key=key)`: Python evaluates the key of every run first, in order, then
/// sorts stably.
fn sorted_by<K: Ord>(
    runs: &[ApplianceRun],
    key: impl Fn(&ApplianceRun) -> Result<K>,
) -> Result<Vec<ApplianceRun>> {
    let mut keyed = runs
        .iter()
        .map(|run| Ok((key(run)?, run.clone())))
        .collect::<Result<Vec<(K, ApplianceRun)>>>()?;
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, run)| run).collect())
}

/// `RunSeparation`: slots between the starts of two consecutive runs, the run plus the
/// minimum gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSeparation {
    /// `slots`: distance after a run that starts with its slot.
    pub slots: Int,
    /// `after_now`: distance after a run in slot 0. It starts at the planning time and not
    /// at the start of the slot, so it can end one slot later.
    pub after_now: Int,
}

impl RunSeparation {
    /// `next_start(start)`: the first slot at which another run may start after the one at
    /// `start`.
    #[must_use]
    pub fn next_start(&self, start: i64) -> Int {
        Int::from(start).add(if start == 0 {
            &self.after_now
        } else {
            &self.slots
        })
    }
}

/// `AppliancePlanInput`: what the planning needs to know about one appliance.
#[derive(Clone, Debug)]
pub struct AppliancePlanInput<'a, S: ApplianceSettings + ?Sized> {
    /// `model`: the appliance (run profile, run in progress).
    pub model: ApplianceTimes<'a, S>,
    /// `runs`: the runs to plan, in chronological order of their allowed slots.
    pub runs: Vec<ApplianceRun>,
    /// `separation`: minimum distance between the starts of consecutive runs.
    pub separation: RunSeparation,
    /// `missing_runs`: due runs that do not fit and are not in `runs`.
    pub missing_runs: Int,
    /// `strict_rule`: the strict rule was used.
    pub strict_rule: bool,
    /// `open_orders`: the cycles that may still run on the first day, `None` if the
    /// completed cycles are counted from the first one.
    pub open_orders: Option<OpenOrders>,
}

/// A dict of the reference by date, in the order of its first insertion.
type ByDate<T> = Vec<(Date, T)>;

/// The start slots of each cycle, in the order of the first insertion of a cycle.
type CycleSlots = Vec<(Int, Vec<i64>)>;

fn entry<'v, T: Default>(map: &'v mut ByDate<T>, date: &Date) -> Result<&'v mut T> {
    let index = match map.iter().position(|(d, _)| same_date(d, date)) {
        Some(index) => index,
        None => {
            push(map, (*date, T::default()), "a dict by date")?;
            map.len() - 1
        }
    };
    Ok(&mut map[index].1)
}

/// `map.setdefault(cycle, []).append(slot)`.
fn add_cycle_slot(map: &mut CycleSlots, cycle: &Int, slot: i64) -> Result<()> {
    let index = match map.iter().position(|(c, _)| c == cycle) {
        Some(index) => index,
        None => {
            push(map, (cycle.clone(), Vec::new()), "the start slots by cycle")?;
            map.len() - 1
        }
    };
    Ok(push(&mut map[index].1, slot, "the start slots of a cycle")?)
}

/// `slot0.add(seconds=slot * slot_seconds).date()`.
fn slot_date(slot0: &DateTime, slot: i64, slot_seconds: f64) -> Result<Date> {
    Ok(add_seconds(slot0, float(slot) * slot_seconds)?.date())
}

/// `plan_appliance(model, slot0, start_slot, allow_missing=..., strict=...)`: the runs an
/// appliance still has to make and the start slots of each.
///
/// # Errors
///
/// `ApplianceDoesNotFitError` if a run has no valid start, unless `allow_missing`; the
/// errors of the start slots.
pub fn plan_appliance<'a, S: ApplianceSettings + ?Sized>(
    mut model: ApplianceTimes<'a, S>,
    slot0: &DateTime,
    start_slot: i64,
    allow_missing: bool,
    strict: bool,
) -> Result<AppliancePlanInput<'a, S>> {
    model.check_fields(&[slot0])?;
    let first_date = slot0.date();
    let completed = model.completed_cycles_on(&first_date);
    let earliest_slot = Int::from(start_slot).max(model.next_cycle_earliest_slot()?);
    // A list of start slots is kept for every cycle.
    let mut allowed_by_cycle = Vec::new();
    let mut relaxed_by_cycle = Vec::new();
    let mut cycle = Int::zero();
    while cycle < model.num_cycles {
        if allowed_by_cycle.len() == CYCLE_BOUND {
            return Err(too_many_cycles(&model.num_cycles));
        }
        let total = model.total_slots;
        let allowed = model.allowed_start_slots(slot0, &earliest_slot, total, Some(&cycle))?;
        // Kept in memory the allocator may refuse; the list of the call is given back.
        let kept = copy(&allowed, "the start slots of a cycle")?;
        push(&mut allowed_by_cycle, kept, "the start slots of each cycle")?;
        push(
            &mut relaxed_by_cycle,
            model.deadline_relaxed,
            "the deadline of each cycle",
        )?;
        cycle = cycle.add(&Int::from(1_i64));
    }
    if allow_missing {
        return plan_open_orders(model, slot0, &allowed_by_cycle, &relaxed_by_cycle, strict);
    }
    let mut groups: Vec<(Option<Date>, Int, Vec<i64>)> = Vec::new();
    if model.schedule_mode == ScheduleMode::Once {
        for (cycle, allowed) in allowed_by_cycle.iter().enumerate() {
            let cycle = Int::from(cycle);
            if cycle >= completed {
                let allowed = copy(allowed, "the start slots of a cycle")?;
                push(&mut groups, (None, cycle, allowed), "the runs of the plan")?;
            }
        }
    } else {
        let mut by_date: ByDate<CycleSlots> = Vec::new();
        for (cycle, allowed) in allowed_by_cycle.iter().enumerate() {
            let cycle = Int::from(cycle);
            for &slot in allowed {
                let date = slot_date(slot0, slot, model.slot_seconds)?;
                if same_date(&date, &first_date) && cycle < completed {
                    continue;
                }
                add_cycle_slot(entry(&mut by_date, &date)?, &cycle, slot)?;
            }
        }
        let mut sorted: Vec<&(Date, CycleSlots)> = by_date.iter().collect();
        sorted.sort_by_key(|(date, _)| date_key(date));
        for (date, cycle_slots) in sorted {
            let mut cycles: Vec<&(Int, Vec<i64>)> = cycle_slots.iter().collect();
            cycles.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (cycle, allowed) in cycles {
                let allowed = copy(allowed, "the start slots of a cycle")?;
                push(
                    &mut groups,
                    (Some(*date), cycle.clone(), allowed),
                    "the runs of the plan",
                )?;
            }
        }
        // A partially elapsed first day may have no feasible remaining run; later complete
        // days must keep all configured cycles.
        for (date, cycle_slots) in &by_date {
            // `set(cycle_slots) != expected`, the cycles from 0 to `num_cycles` (each was
            // given its start slots above), without those below `completed` on the first
            // day. The keys of `cycle_slots` are distinct cycles of that range, so the sets
            // are equal exactly if every key is expected and there are as many keys as
            // expected cycles: counted, without a set of `num_cycles` items.
            let cycles = Int::from(allowed_by_cycle.len());
            let first_day = same_date(date, &first_date);
            let expected = if first_day {
                cycles.sub(&completed.clone().max(Int::zero()).min(cycles.clone()))
            } else {
                cycles
            };
            let unexpected = first_day && cycle_slots.iter().any(|(c, _)| *c < completed);
            if unexpected || Int::from(cycle_slots.len()) != expected {
                return Err(Error::DoesNotFit(format!(
                    "Home appliance '{}' has no complete cycle schedule on {}.",
                    model.device_id,
                    date_text(date)
                )));
            }
        }
    }
    let mut runs = Vec::new();
    reserve(&mut runs, groups.len(), "the runs of the plan")?;
    for (date, cycle, allowed) in groups {
        if allowed.is_empty() {
            return Err(Error::DoesNotFit(format!(
                "Home appliance '{}' cycle {cycle} has no valid start within its windows, \
                 deadline and control horizon.",
                model.device_id
            )));
        }
        let relaxed = cycle
            .to_i64()
            .and_then(|c| usize::try_from(c).ok())
            .and_then(|c| relaxed_by_cycle.get(c).copied())
            .unwrap_or(false);
        runs.push(ApplianceRun {
            cycle,
            date,
            allowed_starts: allowed,
            deadline_relaxed: relaxed,
        });
    }
    // The plan places the runs in this order; cycle numbers identify windows, they do not
    // impose a temporal order.
    let separation = model.separation(slot0)?;
    let mut ordered = fitting_order(&runs, &separation, &Int::zero())?;
    if ordered.is_empty() {
        ordered = sorted_by(&runs, start_order)?;
    }
    let planned = pin_relaxed_runs(&ordered, &separation)?;
    Ok(AppliancePlanInput {
        model,
        runs: planned,
        separation,
        missing_runs: Int::zero(),
        strict_rule: false,
        open_orders: None,
    })
}

/// `_plan_open_orders(...)`: plan the orders that are open in every possible history, as
/// many as fit.
fn plan_open_orders<'a, S: ApplianceSettings + ?Sized>(
    model: ApplianceTimes<'a, S>,
    slot0: &DateTime,
    allowed_by_cycle: &[Vec<i64>],
    relaxed_by_cycle: &[bool],
    strict: bool,
) -> Result<AppliancePlanInput<'a, S>> {
    let separation = model.separation(slot0)?;
    let first_date = slot0.date();
    let once = model.schedule_mode == ScheduleMode::Once;
    let mut by_date: ByDate<Vec<ApplianceRun>> = vec![(first_date, Vec::new())];
    for ((cycle, allowed), &relaxed) in allowed_by_cycle.iter().enumerate().zip(relaxed_by_cycle) {
        let cycle = Int::from(cycle);
        let mut slots: ByDate<Vec<i64>> = Vec::new();
        for &slot in allowed {
            let date = if once {
                first_date
            } else {
                slot_date(slot0, slot, model.slot_seconds)?
            };
            push(entry(&mut slots, &date)?, slot, "the start slots of a day")?;
        }
        for (date, starts) in slots {
            let run = ApplianceRun {
                cycle: cycle.clone(),
                date: if once { None } else { Some(date) },
                allowed_starts: starts,
                deadline_relaxed: relaxed,
            };
            push(entry(&mut by_date, &date)?, run, "the runs of a day")?;
        }
    }
    let now = model.planning_time.clone().unwrap_or_else(|| slot0.clone());
    let (known, unknown, possible, left) = model.open_orders(&now)?;
    let today = by_date.remove(0).1;
    let strict = strict || !exact_rule_applies(&model.num_cycles)?;
    let orders = if strict {
        OpenOrders {
            touched: touched_orders(&known, &unknown, &possible),
            ..OpenOrders::new(model.num_cycles.clone(), left)
        }
    } else {
        // The exact rule applies to at most MAX_EXACT_CYCLES orders.
        let num_orders = model.num_cycles.to_i64().unwrap_or(i64::MAX);
        OpenOrders {
            safe: Some(safe_choices(num_orders, &known, &unknown, &possible)?),
            ..OpenOrders::new(model.num_cycles.clone(), left)
        }
    };
    let zero = Int::zero();
    let chosen = choose_orders(&today, &orders, &separation, &Mask::zero(), &zero)?;
    // An order that is only left out to be careful is not missing: it may have been served.
    let mut missing = if once || !today.is_empty() {
        orders.most().sub(&Int::from(chosen.len()))
    } else {
        Int::zero()
    };
    let mut runs = chosen;
    by_date.sort_by_key(|(date, _)| date_key(date));
    for (_, later) in by_date {
        missing = missing.add(&model.num_cycles.sub(&Int::from(later.len())));
        for run in sorted_by(&later, start_order)? {
            let mut candidate = runs.clone();
            candidate.push(run);
            let option = fitting_order(&candidate, &separation, &zero)?;
            if option.is_empty() {
                missing = missing.add(&Int::from(1_i64));
            } else {
                runs = option;
            }
        }
    }
    let planned = pin_relaxed_runs(&runs, &separation)?;
    Ok(AppliancePlanInput {
        model,
        runs: planned,
        separation,
        missing_runs: missing,
        strict_rule: strict,
        open_orders: Some(orders),
    })
}

/// The index combinations of `itertools.combinations(range(n), size)`, one at a time in
/// its order: the caller stops at the first error, as the reference does.
struct Combinations {
    n: usize,
    indices: Vec<usize>,
    done: bool,
}

fn combinations(n: usize, size: usize) -> Combinations {
    Combinations {
        n,
        indices: (0..size).collect(),
        done: size > n,
    }
}

impl Iterator for Combinations {
    type Item = Vec<usize>;

    fn next(&mut self) -> Option<Vec<usize>> {
        if self.done {
            return None;
        }
        let current = self.indices.clone();
        let (n, size) = (self.n, self.indices.len());
        match (0..size).rev().find(|&i| self.indices[i] != i + n - size) {
            Some(i) => {
                self.indices[i] += 1;
                for j in i + 1..size {
                    self.indices[j] = self.indices[j - 1] + 1;
                }
            }
            None => self.done = true,
        }
        Some(current)
    }
}

/// `_choose_orders(runs, orders, separation, planned=..., earliest=...)`: the runs of the
/// first day to place: as many as are allowed and fit together.
///
/// # Errors
///
/// The `IndexError` of `OpenOrders.allows`.
pub fn choose_orders(
    runs: &[ApplianceRun],
    orders: &OpenOrders,
    separation: &RunSeparation,
    planned: &Mask,
    earliest: &Int,
) -> Result<Vec<ApplianceRun>> {
    if orders.safe.is_none() {
        let mut chosen: Vec<ApplianceRun> = Vec::new();
        for run in sorted_by(runs, start_order)? {
            let mut option = chosen.clone();
            option.push(run);
            let choice = planned.or(&cycle_sum(&option)?);
            if orders.allows(&choice)? {
                let fitting = fitting_order(&option, separation, earliest)?;
                if !fitting.is_empty() {
                    chosen = fitting;
                }
            }
        }
        return Ok(chosen);
    }
    // `min(len(runs), max(orders.left, 0))`: at most the number of runs.
    let left = orders.left.clone().max(Int::zero());
    let most = if left < Int::from(runs.len()) {
        left.to_i64().map_or(0, |l| usize::try_from(l).unwrap_or(0))
    } else {
        runs.len()
    };
    for size in (1..=most).rev() {
        let mut options: Vec<Vec<ApplianceRun>> = Vec::new();
        for indices in combinations(runs.len(), size) {
            let option: Vec<ApplianceRun> = indices.iter().map(|&i| runs[i].clone()).collect();
            if !orders.allows(&planned.or(&cycle_sum(&option)?))? {
                continue;
            }
            let ordered = fitting_order(&option, separation, earliest)?;
            if !ordered.is_empty() {
                push(&mut options, ordered, "the options of the exact rule")?;
            }
        }
        // `min(options, key=sorted last starts)`: the first of equal keys.
        let key = |option: &Vec<ApplianceRun>| -> Result<Vec<i64>> {
            let mut last = option
                .iter()
                .map(ApplianceRun::last)
                .collect::<Result<Vec<i64>>>()?;
            last.sort_unstable();
            Ok(last)
        };
        let mut best: Option<(Vec<i64>, Vec<ApplianceRun>)> = None;
        for option in options {
            let k = key(&option)?;
            if best.as_ref().is_none_or(|(b, _)| k < *b) {
                best = Some((k, option));
            }
        }
        if let Some((_, option)) = best {
            return Ok(option);
        }
    }
    Ok(Vec::new())
}

/// `_may_run_today(planned, cycle, first_date)`: whether a cycle may run on the first day,
/// if no other one does.
fn may_run_today<S: ApplianceSettings + ?Sized>(
    planned: &AppliancePlanInput<'_, S>,
    cycle: &Int,
    first_date: &Date,
) -> Result<bool> {
    match &planned.open_orders {
        Some(orders) => Ok(orders.allows(&bit(cycle)?)?),
        None => Ok(*cycle >= planned.model.completed_cycles_on(first_date)),
    }
}

/// `_start_order(run)`: by the earliest and the latest start, then by cycle.
fn start_order(run: &ApplianceRun) -> Result<(i64, i64, Int)> {
    Ok((run.first()?, run.last()?, run.cycle.clone()))
}

/// `_fitting_order(runs, separation, earliest)`: the earliest windows first, then the
/// reverse pair or the earliest closing windows; empty if none fits.
///
/// # Errors
///
/// `IndexError("tuple index out of range")` for a run without starts, when the runs are
/// sorted.
pub fn fitting_order(
    runs: &[ApplianceRun],
    separation: &RunSeparation,
    earliest: &Int,
) -> Result<Vec<ApplianceRun>> {
    let ordered = sorted_by(runs, start_order)?;
    if fit_in_order(&ordered, separation, earliest) {
        return Ok(ordered);
    }
    let alternative = if ordered.len() == 2 {
        ordered.iter().rev().cloned().collect()
    } else {
        sorted_by(&ordered, ApplianceRun::last)?
    };
    if alternative != ordered && fit_in_order(&alternative, separation, earliest) {
        return Ok(alternative);
    }
    Ok(Vec::new())
}

/// `_fit_in_order(runs, separation, earliest)`: whether all runs fit one after the other,
/// each at its earliest start.
fn fit_in_order(runs: &[ApplianceRun], separation: &RunSeparation, earliest: &Int) -> bool {
    let mut earliest = earliest.clone();
    for run in runs {
        let index = run
            .allowed_starts
            .partition_point(|&s| Int::from(s) < earliest);
        let Some(&start) = run.allowed_starts.get(index) else {
            return false;
        };
        earliest = separation.next_start(start);
    }
    true
}

/// `daily_run_has_no_room(planned, slot0)`: whether a daily appliance has no run although
/// its windows are open.
///
/// # Errors
///
/// The errors of the start slots.
pub fn daily_run_has_no_room<S: ApplianceSettings + ?Sized>(
    planned: &AppliancePlanInput<'_, S>,
    slot0: &DateTime,
) -> Result<bool> {
    let model = &planned.model;
    model.check_fields(&[slot0])?;
    if model.schedule_mode != ScheduleMode::Daily {
        return Ok(false);
    }
    let first_date = slot0.date();
    let planned_today = planned
        .runs
        .iter()
        .any(|run| run.date.as_ref().is_some_and(|d| same_date(d, &first_date)));
    // Nothing is kept for a cycle: a Python int counts them.
    let mut cycle = Int::zero();
    while cycle < model.num_cycles {
        let earliest = model.next_cycle_earliest_slot()?;
        for slot in model.open_start_slots(slot0, &earliest, model.total_slots, &cycle)? {
            let date = slot_date(slot0, slot, model.slot_seconds)?;
            if same_date(&date, &first_date) {
                if !planned_today && may_run_today(planned, &cycle, &first_date)? {
                    return Ok(true);
                }
            } else if planned.runs.is_empty() {
                return Ok(true);
            }
        }
        cycle = cycle.add(&Int::from(1_i64));
    }
    Ok(false)
}

/// `_pin_relaxed_runs(runs, separation)`: the runs of a missed deadline reduced to the
/// earliest joint placement.
fn pin_relaxed_runs(
    runs: &[ApplianceRun],
    separation: &RunSeparation,
) -> Result<Vec<ApplianceRun>> {
    let mut result = Vec::with_capacity(runs.len());
    let mut previous: Option<i64> = None;
    for run in runs {
        let bound = previous.map(|p| separation.next_start(p));
        let usable: Vec<i64> = run
            .allowed_starts
            .iter()
            .copied()
            .filter(|&s| bound.as_ref().is_none_or(|b| Int::from(s) >= *b))
            .collect();
        let starts = match usable.first() {
            Some(&first) if run.deadline_relaxed => vec![first],
            _ => run.allowed_starts.clone(),
        };
        previous = Some(match usable.first() {
            Some(&first) => first,
            None => run.first()?,
        });
        result.push(ApplianceRun {
            cycle: run.cycle.clone(),
            date: run.date,
            allowed_starts: starts,
            deadline_relaxed: run.deadline_relaxed,
        });
    }
    Ok(result)
}

/// `estimate[a:b] += values[:c]` of numpy, with Python's slices and numpy's broadcasting
/// (measured): equal lengths add, one value is added to every slot, and otherwise a
/// target of one slot is a "non-broadcastable output operand" and any other target
/// "operands could not be broadcast together".
fn add_slice(estimate: &mut [f64], a: i128, b: i128, values: &[f64], c: i128) -> Result<()> {
    let clamp = |index: i128, len: usize| -> usize {
        let len_i = i128::try_from(len).unwrap_or(i128::MAX);
        let index = if index < 0 {
            (index + len_i).max(0)
        } else {
            index.min(len_i)
        };
        usize::try_from(index).unwrap_or(0)
    };
    // A slice that ends before its start is empty: `estimate[1:0]`.
    let start = clamp(a, estimate.len());
    let end = clamp(b, estimate.len()).max(start);
    let target_len = end - start;
    let source = &values[..clamp(c, values.len())];
    let source_len = source.len();
    if source_len == target_len {
        for (slot, value) in estimate[start..end].iter_mut().zip(source) {
            *slot += value;
        }
        return Ok(());
    }
    if let [value] = source {
        for slot in &mut estimate[start..end] {
            *slot += value;
        }
        return Ok(());
    }
    Err(value_error(&if target_len == 1 {
        format!(
            "non-broadcastable output operand with shape (1,) doesn't match the broadcast \
             shape ({source_len},)"
        )
    } else {
        format!(
            "operands could not be broadcast together with shapes ({target_len},) \
             ({source_len},) ({target_len},) "
        )
    }))
}

/// `estimate_daily_load(inputs, slot0, start_slot, end_slot, skip_planned_days=...)`:
/// the expected load of the daily appliances over a slot range [Wh per slot].
///
/// # Errors
///
/// The errors of the probes (an [`ApplianceTimes`] of each daily appliance over the range)
/// and of their start slots.
pub fn estimate_daily_load<S: ApplianceSettings + ?Sized>(
    inputs: &[AppliancePlanInput<'_, S>],
    slot0: &DateTime,
    start_slot: i64,
    end_slot: i64,
    skip_planned_days: bool,
) -> Result<Vec<f64>> {
    estimate_daily_load_within(
        inputs,
        slot0,
        start_slot,
        end_slot,
        skip_planned_days,
        CYCLE_BOUND,
    )
}

/// [`estimate_daily_load`] keeping at most `cycle_bound` lists of start slots for each
/// appliance (a test sets a small bound to reach it).
fn estimate_daily_load_within<S: ApplianceSettings + ?Sized>(
    inputs: &[AppliancePlanInput<'_, S>],
    slot0: &DateTime,
    start_slot: i64,
    end_slot: i64,
    skip_planned_days: bool,
    cycle_bound: usize,
) -> Result<Vec<f64>> {
    check_moment(slot0)?;
    let mut estimate = zeros(&Int::from(
        (i128::from(end_slot) - i128::from(start_slot)).max(0),
    ))?;
    if start_slot >= end_slot {
        return Ok(estimate);
    }
    let first_date = slot0.date();
    for item in inputs {
        let appliance = &item.model;
        if appliance.schedule_mode != ScheduleMode::Daily {
            continue;
        }
        // A probe sized to the estimated range shares the parameters (windows, earliest
        // start) but has no deadline.
        let mut probe = ApplianceTimes::new(
            appliance.settings,
            appliance.slot_duration_h,
            end_slot,
            appliance.completed_cycles.clone(),
            None,
            true,
            false,
        )?;
        let mut by_date: ByDate<CycleSlots> = Vec::new();
        // The lists of start slots kept, one for each day and cycle with a start: the
        // cycles without one keep nothing, so a Python int counts them.
        let mut kept: usize = 0;
        let earliest_slot = Int::from(start_slot);
        let mut cycle = Int::zero();
        while cycle < appliance.num_cycles {
            let allowed =
                probe.allowed_start_slots(slot0, &earliest_slot, end_slot, Some(&cycle))?;
            for slot in allowed {
                let date = slot_date(slot0, slot, appliance.slot_seconds)?;
                if same_date(&date, &first_date) && !may_run_today(item, &cycle, &first_date)? {
                    continue;
                }
                let day = entry(&mut by_date, &date)?;
                if !day.iter().any(|(c, _)| *c == cycle) {
                    if kept == cycle_bound {
                        return Err(too_many_cycles(&appliance.num_cycles));
                    }
                    kept += 1;
                }
                add_cycle_slot(day, &cycle, slot)?;
            }
            cycle = cycle.add(&Int::from(1_i64));
        }
        let mut after_planned: Vec<(Option<Date>, Int)> = Vec::new();
        if skip_planned_days {
            let done = |date: &Date, cycle: &Int| {
                item.runs.iter().any(|run| {
                    run.cycle == *cycle && run.date.as_ref().is_some_and(|d| same_date(d, date))
                })
            };
            for (date, cycles) in &mut by_date {
                cycles.retain(|(cycle, _)| !done(date, cycle));
            }
            // The planned runs end and keep their gap before any other run of their day,
            // each at its earliest start after the run before, as in the plan.
            let mut earliest = Int::zero();
            for run in &item.runs {
                let start = run
                    .allowed_starts
                    .iter()
                    .copied()
                    .find(|&s| Int::from(s) >= earliest);
                let start = match start {
                    Some(start) => start,
                    None => run.first()?,
                };
                earliest = item.separation.next_start(start);
                let same = |d: &Option<Date>| match (d, &run.date) {
                    (None, None) => true,
                    (Some(a), Some(b)) => same_date(a, b),
                    _ => false,
                };
                match after_planned.iter_mut().find(|(d, _)| same(d)) {
                    Some(entry) => {
                        if earliest > entry.1 {
                            entry.1 = earliest.clone();
                        }
                    }
                    None => after_planned.push((run.date, Int::zero().max(earliest.clone()))),
                }
            }
        }
        let separation = &item.separation;
        let first_start = Int::from(start_slot).max(appliance.next_cycle_earliest_slot()?);
        for (date, cycle_slots) in &by_date {
            let planned_after = after_planned
                .iter()
                .find(|(d, _)| d.as_ref().is_some_and(|d| same_date(d, date)))
                .map_or_else(Int::zero, |(_, e)| e.clone());
            let mut earliest = first_start.clone().max(planned_after);
            // `cycle_slots[c][0]`: each list holds the slot it was made for.
            let first_of = |cycle: &Int| {
                cycle_slots
                    .iter()
                    .find(|(c, _)| c == cycle)
                    .and_then(|(_, s)| s.first().copied())
            };
            let mut order: Vec<Int> = cycle_slots.iter().map(|(c, _)| c.clone()).collect();
            order.sort_by_key(|c| first_of(c));
            if same_date(date, &first_date)
                && let Some(open_orders) = &item.open_orders
            {
                let mut possible = Vec::new();
                for (cycle, slots) in cycle_slots {
                    let free: Vec<i64> = slots
                        .iter()
                        .copied()
                        .filter(|&s| Int::from(s) >= earliest)
                        .collect();
                    if !free.is_empty() {
                        possible.push(ApplianceRun {
                            cycle: cycle.clone(),
                            date: Some(*date),
                            allowed_starts: free,
                            deadline_relaxed: false,
                        });
                    }
                }
                let planned = cycle_sum(
                    item.runs
                        .iter()
                        .filter(|run| run.date.as_ref().is_some_and(|d| same_date(d, date))),
                )?;
                let chosen = choose_orders(
                    &possible,
                    open_orders,
                    separation,
                    &if skip_planned_days {
                        planned
                    } else {
                        Mask::zero()
                    },
                    &earliest,
                )?;
                order = chosen.iter().map(|run| run.cycle.clone()).collect();
            } else if cycle_slots.len() > 1 {
                // `order` holds the cycles of `cycle_slots`.
                let candidates: Vec<ApplianceRun> = order
                    .iter()
                    .filter_map(|c| cycle_slots.iter().find(|(cycle, _)| cycle == c))
                    .map(|(c, s)| ApplianceRun {
                        cycle: c.clone(),
                        date: Some(*date),
                        allowed_starts: s.clone(),
                        deadline_relaxed: false,
                    })
                    .collect();
                let fitting = fitting_order(&candidates, separation, &earliest)?;
                if !fitting.is_empty() {
                    order = fitting.iter().map(|run| run.cycle.clone()).collect();
                }
            }
            for cycle in order {
                let slots = cycle_slots
                    .iter()
                    .find(|(c, _)| *c == cycle)
                    .map_or(&[][..], |(_, s)| s.as_slice());
                let Some(&start) = slots.iter().find(|&&s| Int::from(s) >= earliest) else {
                    continue;
                };
                earliest = separation.next_start(start);
                let (start, start_slot) = (i128::from(start), i128::from(start_slot));
                let run_end = (start + i128::from(appliance.run_slots)).min(i128::from(end_slot));
                add_slice(
                    &mut estimate,
                    start - start_slot,
                    run_end - start_slot,
                    &appliance.run_energy_wh,
                    run_end - start,
                )?;
            }
        }
    }
    Ok(estimate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A daily appliance of `num_cycles` cycles without windows, a 1 h run of 1000 Wh.
    struct Daily {
        num_cycles: Int,
    }

    impl ApplianceSettings for Daily {
        fn device_id(&self) -> &str {
            "washer"
        }
        fn schedule_mode(&self) -> ScheduleMode {
            ScheduleMode::Daily
        }
        fn earliest_start_datetime(&self) -> Option<&DateTime> {
            None
        }
        fn deadline_datetime(&self) -> Option<&DateTime> {
            None
        }
        fn deadline_policy(&self) -> DeadlinePolicy {
            DeadlinePolicy::BestEffort
        }
        fn effective_num_cycles(&self) -> std::result::Result<Int, eos_timewindow::Error> {
            Ok(self.num_cycles.clone())
        }
        fn min_cycle_gap_h(&self) -> Int {
            Int::zero()
        }
        fn time_windows(&self) -> Option<&[TimeWindow]> {
            None
        }
        fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]> {
            None
        }
        fn load_profile_power_w(&self) -> Option<&[f64]> {
            None
        }
        fn load_profile_interval_seconds(&self) -> Option<Int> {
            None
        }
        fn duration_h(&self) -> Option<i64> {
            Some(1)
        }
        fn consumption_wh(&self) -> Option<Int> {
            Some(Int::from(1000_i64))
        }
    }

    fn midnight() -> DateTime {
        DateTime::new(
            eos_time::datetime::Naive::new(2024, 1, 1, 0, 0, 0, 0).expect("a date-time"),
            0,
            Some(eos_time::tz::utc()),
            eos_time::datetime::DtClass::Pendulum,
        )
    }

    /// The bound counts the lists the estimate keeps, not the index of a cycle: with
    /// `n - 1` of `n` cycles done, one cycle is due and one list is kept. The reference
    /// (`estimate_daily_load([AppliancePlanInput(ApplianceTimes(s, 1., 1,
    /// completed_cycles=n - 1), (), 1)], midnight, 0, 1)`) gives `[1000.0]` for n = 4, 5
    /// and 6, as the review measured; the port, with a bound of 4 lists, does too.
    #[test]
    fn the_estimate_bounds_the_lists_it_keeps() {
        for n in [4_i64, 5, 6] {
            let settings = Daily {
                num_cycles: Int::from(n),
            };
            let model =
                ApplianceTimes::new(&settings, 1.0, 1, Int::from(n - 1), None, false, false)
                    .expect("an appliance");
            let input = AppliancePlanInput {
                model,
                runs: Vec::new(),
                separation: RunSeparation {
                    slots: Int::from(1_i64),
                    after_now: Int::from(1_i64),
                },
                missing_runs: Int::zero(),
                strict_rule: false,
                open_orders: None,
            };
            let estimate = estimate_daily_load_within(&[input], &midnight(), 0, 1, false, 4)
                .unwrap_or_else(|e| panic!("{n} cycles: {e}"));
            assert_eq!(estimate, vec![1000.0], "{n} cycles");
        }
    }
}
