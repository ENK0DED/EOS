//! `src/akkudoktoreos/config/configabc.py`: the time windows of the configuration and the
//! small items at the top of the module.
//!
//! The classes are pydantic models in the reference. This module ports their logic and
//! their validators as plain functions; the constructors ([`TimeWindow::new`],
//! [`ValueTimeWindow::new`]) take typed fields and run what pydantic runs for them, in its
//! order: the before-validator, the type validation of the field (the classes of
//! `datetimeutil` and `pydantic_extra_types`), the after-validators and constraints in the
//! order of the fields, then the model validator. They return the first failure as it is;
//! the `ValidationError` that pydantic builds around it, the lax conversion of raw input,
//! `model_dump`, the field metadata and the `pd.Series` of the two `to_series` methods
//! (which return the timestamps and values they would hand to pandas) are not ported
//! here.
//!
//! Date-times keep the class of the reference ([`DtClass`]): a `datetime.datetime` has no
//! `add`, `subtract` or `day_of_week` (`AttributeError`), and its arithmetic is that of the
//! standard library; the pendulum classes go through pendulum's operators
//! (`eos_time::duration`). The clock of `pendulum.today()` is that of the current
//! `eos_time::context::Context`.
//!
//! The fields of `eos_time`'s dates, times, date-times, durations and zones are public and
//! can hold values that no Python object holds: month 13, day 0, hour 24, fold 2, a
//! `datetime.timezone` offset of 24 hours or more, and such a date or date-time as an end
//! point of an `Interval`. Every public function here that reads a date, time, date-time,
//! duration, `Input` or window returns `NotImplementedError` for them before anything
//! else, an input without a counterpart in the reference: the constructors (each field,
//! also inside the `Input` of `duration`), [`pydantic_duration`] and the validators of
//! durations, the methods of [`TimeWindow`] (their arguments and the window's own
//! `start_time`, `end_time`, `date` and `duration`), and the methods of the sequences
//! (their arguments and every window of the sequence). Not checked: the list operations
//! of the sequences (`len`, `iter`, `get`, `add_window`, `remove_window`,
//! `clear_windows`), which read no field; `require_naive_time`, which returns no error and
//! only copies the time; the zone data of a named zone, which is what `eos_time` loaded;
//! and the numbers of a duration, which are ints of any size in Python too.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use eos_numeric::{NdArray, PyException, py};
use eos_time::datetime::{
    Date, DateClass, DateTime, DtClass, Naive, Replace, Time, TimeClass, Units,
};
use eos_time::datetimeutil::{self, Formatted, Input};
use eos_time::duration::{DurClass, Duration, IntervalEnd};
use eos_time::error::{Kind, PyError};
use eos_time::pystr;
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{Tz, TzArg};

use crate::babel;
use crate::error::{Error, Result};

// ---------------------------------------------------------------- small items

/// `ConfigSaveMode` (a `StrEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigSaveMode {
    /// `AUTOMATIC`.
    Automatic,
    /// `MANUAL`.
    Manual,
}

impl ConfigSaveMode {
    /// The members in the order of the class.
    pub const MEMBERS: [ConfigSaveMode; 2] = [ConfigSaveMode::Automatic, ConfigSaveMode::Manual];

    /// `.value` (and `str()` of the member).
    pub fn value(self) -> &'static str {
        match self {
            Self::Automatic => "AUTOMATIC",
            Self::Manual => "MANUAL",
        }
    }

    /// `ConfigSaveMode(value)`.
    ///
    /// # Errors
    ///
    /// `ValueError("'x' is not a valid ConfigSaveMode")`.
    pub fn from_value(value: &str) -> Result<Self> {
        Self::MEMBERS
            .into_iter()
            .find(|m| m.value() == value)
            .ok_or_else(|| not_a_member(value, "ConfigSaveMode"))
    }
}

/// `OHMRAKEL42_ALGORITHM_NAME`.
pub const OHMRAKEL42_ALGORITHM_NAME: &str = "OHMRAKEL42";

/// `ConfigScope` (a `StrEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigScope {
    /// `GENERAL`.
    General,
    /// `OHMRAKEL42`.
    Ohmrakel42,
    /// `UNUSED`.
    Unused,
}

impl ConfigScope {
    /// The members in the order of the class.
    pub const MEMBERS: [ConfigScope; 3] = [
        ConfigScope::General,
        ConfigScope::Ohmrakel42,
        ConfigScope::Unused,
    ];

    /// `.value` (and `str()` of the member).
    pub fn value(self) -> &'static str {
        match self {
            Self::General => "GENERAL",
            Self::Ohmrakel42 => OHMRAKEL42_ALGORITHM_NAME,
            Self::Unused => "UNUSED",
        }
    }

    /// `ConfigScope(value)`.
    ///
    /// # Errors
    ///
    /// `ValueError("'x' is not a valid ConfigScope")`.
    pub fn from_value(value: &str) -> Result<Self> {
        Self::MEMBERS
            .into_iter()
            .find(|m| m.value() == value)
            .ok_or_else(|| not_a_member(value, "ConfigScope"))
    }
}

fn not_a_member(value: &str, class: &str) -> Error {
    Error::value(format!("{} is not a valid {class}", pystr::repr(value)))
}

/// `is_home_assistant_addon()` with `os.environ` passed in.
pub fn is_home_assistant_addon(environ: &BTreeMap<String, String>) -> bool {
    environ.contains_key("HASSIO_TOKEN") || environ.contains_key("SUPERVISOR_TOKEN")
}

/// `runtime_environment()` with `os.environ`, `sys.version` and
/// `os.path.exists("/.dockerenv")` passed in.
///
/// # Errors
///
/// `IndexError("list index out of range")` for a `sys.version` without a word
/// (`sys.version.split()[0]`).
pub fn runtime_environment(
    environ: &BTreeMap<String, String>,
    sys_version: &str,
    dockerenv_exists: bool,
) -> Result<String> {
    // `str.split()`: words between runs of Python's white space.
    let python_version = sys_version
        .split(pystr::is_space)
        .find(|word| !word.is_empty())
        .ok_or_else(|| Error::new(Kind::IndexError, "list index out of range"))?;
    let ha_version = || {
        environ
            .get("HOMEASSISTANT_VERSION")
            .map_or("unknown", String::as_str)
    };
    if is_home_assistant_addon(environ) {
        return Ok(format!(
            "Home Assistant add-on (HA {}, Python {python_version})",
            ha_version()
        ));
    }
    if environ.contains_key("HOMEASSISTANT_CONFIG") {
        return Ok(format!(
            "Home Assistant Core (HA {}, Python {python_version})",
            ha_version()
        ));
    }
    if dockerenv_exists {
        return Ok(format!("Docker container (Python {python_version})"));
    }
    Ok(format!("Standalone Python (Python {python_version})"))
}

// ---------------------------------------------------------------- date-time operations

/// `calendar.day_name` in the C locale (and in every English locale of glibc).
pub const C_DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn is_stdlib(dt: &DateTime) -> bool {
    dt.class == DtClass::Stdlib
}

/// The `AttributeError` of a method that `datetime.datetime` does not have.
fn no_attribute(name: &str) -> Error {
    Error::new(
        Kind::AttributeError,
        format!("'datetime.datetime' object has no attribute '{name}'"),
    )
}

fn float_to_int(error: &py::FloatToIntError) -> Error {
    let kind = match error.class_name() {
        "OverflowError" => Kind::OverflowError,
        _ => Kind::ValueError,
    };
    Error::new(kind, error.to_string())
}

/// `math.ceil(x)`.
fn ceil(x: f64) -> Result<i64> {
    py::ceil(x).map_err(|e| float_to_int(&e))
}

/// `datetime.replace(hour=..., minute=..., second=..., microsecond=..., fold=...)` of the
/// standard library: the fields as they are, the zone kept.
fn std_replace_clock(dt: &DateTime, clock: [u32; 4], fold: u8) -> DateTime {
    let [hour, minute, second, microsecond] = clock;
    DateTime::new(
        Naive {
            hour,
            minute,
            second,
            microsecond,
            ..dt.n
        },
        fold,
        dt.tz.clone(),
        dt.class,
    )
}

/// `datetimeutil.start_of_day(moment)`; for a `datetime.datetime` its own `replace`, which
/// changes no other field, so the first candidate is always on the same day.
fn start_of_day(moment: &DateTime) -> Result<DateTime> {
    if is_stdlib(moment) {
        return Ok(std_replace_clock(moment, [0, 0, 0, 0], 0));
    }
    Ok(datetimeutil::start_of_day(moment)?)
}

/// The `NotImplementedError` for fields that no Python value holds (`what` names the
/// type, `reason` is the `ValueError` message of Python's constructor).
fn outside_python(what: &str, reason: &str) -> Error {
    Error::new(
        Kind::NotImplementedError,
        format!("no Python {what} has these fields: {reason}"),
    )
}

/// The fields of `dt` are those of a Python `datetime` (year 1 to 9999, a day of its
/// month, a clock of 0..23, 0..59, 0..59, 0..999999, a fold of 0 or 1 and a zone of
/// [`check_zone`]); the public fields of `eos_time` can hold others, which its calendar
/// indexes by.
///
/// # Errors
///
/// `NotImplementedError("no Python datetime has these fields: ...")`.
pub fn check_datetime(dt: &DateTime) -> Result<()> {
    let n = &dt.n;
    eos_time::calendar::check_date(n.year, i64::from(n.month), i64::from(n.day))
        .and_then(|()| {
            eos_time::calendar::check_time(
                i64::from(n.hour),
                i64::from(n.minute),
                i64::from(n.second),
                i64::from(n.microsecond),
                i64::from(dt.fold),
            )
        })
        .map_err(|reason| outside_python("datetime", &reason))?;
    check_zone(dt.tz.as_ref())
}

/// Microseconds of a day: `datetime.timezone` takes offsets strictly within it.
const DAY_MICROSECONDS: i128 = 86_400_000_000;

/// A zone that a Python object can be: `datetime.timezone(offset)` refuses an offset of
/// 24 hours or more ("offset must be a timedelta strictly between ..."). pendulum's
/// `FixedTimezone` takes any offset (Python raises when it is used, as `eos_time` does),
/// and the data of a named zone is what `eos_time` loaded.
fn check_zone(tz: Option<&Tz>) -> Result<()> {
    if let Some(Tz::Std(zone)) = tz {
        let offset = zone.offset.total_microseconds();
        if offset <= -DAY_MICROSECONDS || offset >= DAY_MICROSECONDS {
            return Err(outside_python(
                "timezone",
                "offset must be a timedelta strictly between -timedelta(hours=24) and \
                 timedelta(hours=24).",
            ));
        }
    }
    Ok(())
}

/// [`check_datetime`] of an optional date-time.
fn check_reference(dt: Option<&DateTime>) -> Result<()> {
    dt.map_or(Ok(()), check_datetime)
}

/// The end points of an `Interval` are Python values ([`check_datetime`],
/// [`check_date`]); the numbers of a duration are ints, which Python holds all of.
///
/// # Errors
///
/// `NotImplementedError("no Python datetime has these fields: ...")` for an end of its
/// interval.
pub fn check_duration(duration: &Duration) -> Result<()> {
    if let Some(interval) = &duration.interval {
        for end in [&interval.start, &interval.end] {
            match end {
                IntervalEnd::DateTime(dt) => check_datetime(dt)?,
                IntervalEnd::Date(date) => check_date(date)?,
            }
        }
    }
    Ok(())
}

/// [`check_duration`] of an optional duration.
fn check_opt_duration(duration: Option<&Duration>) -> Result<()> {
    duration.map_or(Ok(()), check_duration)
}

/// The dates, times, date-times, durations and zones of `input`, also inside tuples,
/// lists and dicts, are Python values.
fn check_input(input: &Input) -> Result<()> {
    match input {
        Input::DateTime(dt) => check_datetime(dt),
        Input::Date(date) => check_date(date),
        Input::Time(time) => check_time(time),
        Input::Duration(duration) => check_duration(duration),
        Input::Zone(tz) => check_zone(Some(tz)),
        Input::Tuple(items) | Input::List(items) => items.iter().try_for_each(check_input),
        Input::Dict(entries) => entries.iter().try_for_each(|(_, v)| check_input(v)),
        Input::None
        | Input::Bool(_)
        | Input::Int(_)
        | Input::BigInt(_)
        | Input::Float(_)
        | Input::Str(_) => Ok(()),
    }
}

/// The fields of `date` are those of a Python `date`.
///
/// # Errors
///
/// `NotImplementedError("no Python date has these fields: ...")`.
pub fn check_date(date: &Date) -> Result<()> {
    eos_time::calendar::check_date(date.year, i64::from(date.month), i64::from(date.day))
        .map_err(|reason| outside_python("date", &reason))
}

/// The fields of `time` are those of a Python `time`.
fn check_time(time: &Time) -> Result<()> {
    eos_time::calendar::check_time(
        i64::from(time.hour),
        i64::from(time.minute),
        i64::from(time.second),
        i64::from(time.microsecond),
        i64::from(time.fold),
    )
    .map_err(|reason| outside_python("time", &reason))?;
    check_zone(time.tz.as_ref())
}

/// `dt.replace(hour=t.hour, minute=t.minute, second=t.second, microsecond=t.microsecond,
/// fold=1)`.
fn replace_clock(dt: &DateTime, t: &Time) -> Result<DateTime> {
    if is_stdlib(dt) {
        return Ok(std_replace_clock(
            dt,
            [t.hour, t.minute, t.second, t.microsecond],
            1,
        ));
    }
    Ok(dt.p_replace(&Replace {
        hour: Some(i64::from(t.hour)),
        minute: Some(i64::from(t.minute)),
        second: Some(i64::from(t.second)),
        microsecond: Some(i64::from(t.microsecond)),
        fold: Some(1),
        ..Replace::default()
    })?)
}

/// `dt + delta`.
fn plus(dt: &DateTime, delta: &Duration) -> Result<DateTime> {
    if is_stdlib(dt) {
        // `datetime.__add__` takes every `timedelta`, pendulum's subclasses too.
        return Ok(dt.add_td(&delta.td)?);
    }
    Ok(dt.plus_duration(delta)?)
}

/// `dt - delta`.
fn minus(dt: &DateTime, delta: &Duration) -> Result<DateTime> {
    if is_stdlib(dt) {
        // `datetime - timedelta` adds with the factor -1; the negated `timedelta.min` is no
        // `timedelta`, but adding it leaves the range of every date-time.
        let negated = delta
            .td
            .neg()
            .map_err(|_| PyError::overflow("date value out of range"))?;
        return Ok(dt.add_td(&negated)?);
    }
    Ok(dt.minus_duration(delta)?)
}

/// `a - b` of two date-times: a `timedelta` for two standard-library values, else the
/// `Interval` of pendulum (`__sub__`, or `b.__rsub__(a)` for a standard-library `a`), see
/// `DateTime::minus_datetime`.
fn difference(a: &DateTime, b: &DateTime) -> Result<Duration> {
    Ok(a.minus_datetime(b)?)
}

fn units_days(days: i64) -> Units {
    Units {
        days: Num::Int(days),
        ..Units::default()
    }
}

fn units_seconds(seconds: f64) -> Units {
    Units {
        seconds: Num::Float(seconds),
        ..Units::default()
    }
}

/// `dt.add(days=days)`.
fn add_days(dt: &DateTime, days: i64) -> Result<DateTime> {
    if is_stdlib(dt) {
        return Err(no_attribute("add"));
    }
    Ok(dt.add(&units_days(days))?)
}

/// `dt.subtract(days=days)`.
fn subtract_days(dt: &DateTime, days: i64) -> Result<DateTime> {
    if is_stdlib(dt) {
        return Err(no_attribute("subtract"));
    }
    Ok(dt.subtract(&units_days(days))?)
}

/// `dt.add(seconds=seconds)`.
fn add_seconds(dt: &DateTime, seconds: f64) -> Result<DateTime> {
    if is_stdlib(dt) {
        return Err(no_attribute("add"));
    }
    Ok(dt.add(&units_seconds(seconds))?)
}

/// `dt.subtract(seconds=seconds)`.
fn subtract_seconds(dt: &DateTime, seconds: f64) -> Result<DateTime> {
    if is_stdlib(dt) {
        return Err(no_attribute("subtract"));
    }
    Ok(dt.subtract(&units_seconds(seconds))?)
}

/// `dt.day_of_week` (Monday 0).
fn day_of_week(dt: &DateTime) -> Result<u32> {
    if is_stdlib(dt) {
        return Err(no_attribute("day_of_week"));
    }
    Ok(dt.day_of_week())
}

/// `pendulum.today()`: `now("local").start_of("day")`.
fn today() -> Result<DateTime> {
    Ok(DateTime::now(&TzArg::Local)?.start_of("day")?)
}

/// `a > b` of two `timedelta`s (pendulum's classes do not override the comparison).
fn duration_gt(a: &Duration, b: &Duration) -> bool {
    a.td.total_microseconds() > b.td.total_microseconds()
}

/// `Duration()` of `pydantic_extra_types` (the default `Duration(0)` is the same value).
pub fn zero_duration() -> Duration {
    Duration {
        class: DurClass::Pydantic,
        ..Duration::timedelta(TimeDelta::ZERO)
    }
}

/// `a + b` of pendulum's `Duration.__add__`: `a.__class__(seconds=a.total_seconds() +
/// b.total_seconds())`.
fn duration_sum(a: &Duration, b: &Duration) -> Result<Duration> {
    let z = Num::ZERO;
    let seconds = Num::Float(a.total_seconds() + b.total_seconds());
    Ok(Duration::new(z, seconds, z, z, z, z, z, 0, 0, a.class)?)
}

/// The wall-clock floor of the grid methods: `start` less `wall_s % interval_s`, where
/// `wall_s` is the time of day in seconds.
fn floor_to_interval(start: &DateTime, interval_s: f64) -> Result<DateTime> {
    let n = start.n;
    let whole = i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second);
    // `int + microsecond / 1_000_000`: the quotient of two exact ints, then the sum.
    #[allow(clippy::cast_precision_loss)]
    let wall_s = whole as f64 + f64::from(n.microsecond) / 1_000_000.0;
    let remainder_s = py::modulo(wall_s, interval_s)
        .map_err(|e| Error::new(Kind::ZeroDivisionError, e.to_string()))?;
    if remainder_s != 0.0 {
        return subtract_seconds(start, remainder_s);
    }
    Ok(start.clone())
}

/// Whether two date-times are the same state for the grid loop (fields, fold, zone, class).
fn same_state(a: &DateTime, b: &DateTime) -> bool {
    let zones = match (&a.tz, &b.tz) {
        (None, None) => true,
        (Some(x), Some(y)) => x.is(y),
        _ => false,
    };
    a.n == b.n && a.fold == b.fold && a.class == b.class && zones
}

/// The most values of a grid: the floats of 2^35 bytes, the memory bound of
/// `eos_numeric` ([`eos_numeric::MEMORY_BOUND`]), so 2^32 values.
const MAX_GRID_VALUES: u64 = eos_numeric::MEMORY_BOUND / 8;

/// The grid loop of `to_array`: `step(current)` while `(end - current).total_seconds() > 0`,
/// then `current = current.add(seconds=interval_s)`; the values that `step` returns are
/// appended, a step that returns `None` appends nothing (`dropna` without a value).
///
/// The reference appends one float per value to a list. Where the list would outgrow the
/// memory bound of `eos_numeric`, its answer depends on its machine (`MemoryError` or the
/// end of the process): here a grid of up to `limit` values (2^32 outside the tests)
/// passes, and the `MemoryError` comes before the value beyond them would be appended;
/// steps that append nothing are not counted. A step that does not move (an interval of
/// 0 seconds, or one that rounds to 0 microseconds), with which the reference never ends,
/// is a `MemoryError` at once, also when it appends nothing. A negative interval walks
/// back like the reference until the arithmetic leaves the range of the date-times and
/// raises.
fn walk_grid(
    start: &DateTime,
    end: &DateTime,
    interval_s: f64,
    limit: u64,
    mut step: impl FnMut(&DateTime) -> Result<Option<f64>>,
) -> Result<Vec<f64>> {
    let mut values = Vec::new();
    let mut current = start.clone();
    while difference(end, &current)?.total_seconds() > 0.0 {
        if let Some(value) = step(&current)? {
            if values.len() as u64 >= limit {
                return Err(Error::new(
                    Kind::MemoryError,
                    format!(
                        "the grid has more than {limit} values: their floats outgrow the \
                         memory bound"
                    ),
                ));
            }
            values.push(value);
        }
        let next = add_seconds(&current, interval_s)?;
        if same_state(&next, &current) {
            return Err(Error::new(
                Kind::MemoryError,
                "the grid does not advance: the reference collects steps until its memory \
                 ends",
            ));
        }
        current = next;
    }
    Ok(values)
}

/// The grid arguments of `to_array`.
struct Grid<'a> {
    start_datetime: &'a DateTime,
    end_datetime: &'a DateTime,
    interval: &'a Duration,
    boundary: &'a str,
    align_to_interval: bool,
}

impl Grid<'_> {
    /// The checks and the start of `to_array`, then [`walk_grid`] with at most `limit`
    /// values.
    fn walk(
        &self,
        limit: u64,
        step: impl FnMut(&DateTime) -> Result<Option<f64>>,
    ) -> Result<Vec<f64>> {
        check_datetime(self.start_datetime)?;
        check_datetime(self.end_datetime)?;
        check_duration(self.interval)?;
        check_boundary(self.boundary)?;
        let interval_s = self.interval.total_seconds();
        let start = if self.align_to_interval && interval_s > 0.0 {
            floor_to_interval(self.start_datetime, interval_s)?
        } else {
            self.start_datetime.clone()
        };
        walk_grid(&start, self.end_datetime, interval_s, limit, step)
    }
}

/// The grid of `to_array` and `to_series` with the step of a caller: the checks and the
/// aligned start of `to_array`, then the loop of [`walk_grid`]. Returns the instants of
/// the values (the `timestamps` of `to_series`: an instant for each value `step` gives,
/// none where it gives none) and the values.
///
/// # Errors
///
/// Those of [`TimeWindowSequence::to_array`] and of `step`.
pub fn context_grid(
    start_datetime: &DateTime,
    end_datetime: &DateTime,
    interval: &Duration,
    boundary: &str,
    align_to_interval: bool,
    mut step: impl FnMut(&DateTime) -> Result<Option<f64>>,
) -> Result<(Vec<DateTime>, Vec<f64>)> {
    let grid = Grid {
        start_datetime,
        end_datetime,
        interval,
        boundary,
        align_to_interval,
    };
    let mut timestamps = Vec::new();
    let values = grid.walk(MAX_GRID_VALUES, |current| {
        let value = step(current)?;
        if value.is_some() {
            timestamps.push(current.clone());
        }
        Ok(value)
    })?;
    Ok((timestamps, values))
}

/// The check of `boundary` that opens every `to_array`.
fn check_boundary(boundary: &str) -> Result<()> {
    if boundary != "context" {
        return Err(Error::value(format!(
            "Unsupported boundary {}. Only 'context' is supported.",
            pystr::repr(boundary)
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------- TimeWindow

/// `day_of_week` of a window: `Optional[Union[int, str]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DayOfWeek {
    /// An int (0 Monday to 6 Sunday after validation).
    Int(i64),
    /// A weekday name (only before the model validator has run).
    Str(String),
}

/// `TimeWindow`: a daily or date window from `start_time` lasting `duration`.
#[derive(Clone, Debug)]
pub struct TimeWindow {
    /// `start_time`, naive after validation.
    pub start_time: Time,
    /// `duration`, default `Duration(0)` ([`zero_duration`]).
    pub duration: Duration,
    /// `end_time`, default `None`.
    pub end_time: Option<Time>,
    /// `day_of_week`, default `None`.
    pub day_of_week: Option<DayOfWeek>,
    /// `date`, default `None`.
    pub date: Option<Date>,
    /// `month`, default `None` (1 to 12).
    pub month: Option<i64>,
    /// `locale`, default `None`.
    pub locale: Option<String>,
}

/// The fields a `TimeWindow` is built from, typed (before pydantic's validation).
#[derive(Clone, Debug)]
pub struct TimeWindowInit {
    /// `start_time` (required).
    pub start_time: Time,
    /// `duration`: any value `to_duration` takes; `None` keeps the default, which pydantic
    /// does not validate.
    pub duration: Option<Input>,
    /// `end_time`.
    pub end_time: Option<Time>,
    /// `day_of_week`.
    pub day_of_week: Option<DayOfWeek>,
    /// `date`.
    pub date: Option<Date>,
    /// `month`.
    pub month: Option<i64>,
    /// `locale`.
    pub locale: Option<String>,
}

impl TimeWindowInit {
    /// The fields with `start_time` and the defaults of the others.
    pub fn new(start_time: Time) -> Self {
        Self {
            start_time,
            duration: None,
            end_time: None,
            day_of_week: None,
            date: None,
            month: None,
            locale: None,
        }
    }
}

/// A numeric constraint of a field (`Field(ge=..., le=...)`) that a value fails: one entry
/// of pydantic's `ValidationError`, not an exception.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Constraint {
    /// `ge`: `greater_than_equal`, the bound as the field writes it.
    GreaterThanEqual(&'static str),
    /// `le`: `less_than_equal`.
    LessThanEqual(&'static str),
}

impl Constraint {
    /// The error type of pydantic.
    pub fn error_type(&self) -> &'static str {
        match self {
            Self::GreaterThanEqual(_) => "greater_than_equal",
            Self::LessThanEqual(_) => "less_than_equal",
        }
    }

    /// The message of pydantic.
    pub fn message(&self) -> String {
        match self {
            Self::GreaterThanEqual(limit) => {
                format!("Input should be greater than or equal to {limit}")
            }
            Self::LessThanEqual(limit) => format!("Input should be less than or equal to {limit}"),
        }
    }
}

/// What failed in a constructor.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// A validator raised. pydantic wraps a `ValueError` ([`Error::is_value_error`]) in its
    /// `ValidationError` as `value_error` with the message `Value error, {str(error)}`; any
    /// other exception leaves the constructor as it is.
    Raised(Error),
    /// A constraint of the field.
    Constraint(Constraint),
}

/// The first failure of a constructor and where it happened.
#[derive(Clone, Debug, PartialEq)]
pub struct InitError {
    /// The field (`None`: the model validator, location `()`).
    pub loc: Option<&'static str>,
    /// What failed.
    pub failure: Failure,
}

impl InitError {
    fn raised(loc: Option<&'static str>, error: impl Into<Error>) -> Self {
        Self {
            loc,
            failure: Failure::Raised(error.into()),
        }
    }
}

/// The failures of the fields as pydantic collects them: a `ValueError` or a constraint is
/// kept and the next field is validated; any other exception leaves the constructor at
/// once, whatever failed before. The model validator only runs without a failure.
#[derive(Default)]
struct Collected {
    first: Option<InitError>,
}

impl Collected {
    /// The value of a field, `None` if it failed with a `ValueError`.
    fn field<T>(
        &mut self,
        loc: &'static str,
        outcome: Result<T>,
    ) -> std::result::Result<Option<T>, InitError> {
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.is_value_error() => {
                self.first
                    .get_or_insert(InitError::raised(Some(loc), error));
                Ok(None)
            }
            Err(error) => Err(InitError::raised(Some(loc), error)),
        }
    }

    fn constraint(&mut self, loc: &'static str, constraint: Constraint) {
        self.first.get_or_insert(InitError {
            loc: Some(loc),
            failure: Failure::Constraint(constraint),
        });
    }

    /// The first failure, if any.
    fn finish(self) -> std::result::Result<(), InitError> {
        self.first.map_or(Ok(()), Err)
    }
}

/// The type validation of a `datetimeutil.Time` field (`Time._validate`), then
/// `require_naive_time`.
fn time_field(value: &Time) -> std::result::Result<Time, PyError> {
    let validated = datetimeutil::time_validate(&Input::Time(value.clone()))?;
    Ok(TimeWindow::require_naive_time(Some(validated)).unwrap_or_else(|| value.clone()))
}

/// The type validation of a `pydantic_extra_types` `Duration` field (`Duration._validate`)
/// of a `timedelta`: a pendulum `Duration` (also an `Interval`) is rebuilt from its years,
/// months, weeks, remaining days, hours, minutes, remaining seconds and microseconds, a
/// plain `timedelta` from its days, seconds and microseconds.
///
/// # Errors
///
/// The `OverflowError` of the `timedelta`.
pub fn pydantic_duration(value: &Duration) -> Result<Duration> {
    check_duration(value)?;
    let z = Num::ZERO;
    let int = Num::Int;
    if value.class == DurClass::Timedelta {
        return Ok(Duration::new(
            int(value.td.days()),
            int(value.td.seconds()),
            int(value.td.microseconds()),
            z,
            z,
            z,
            z,
            0,
            0,
            DurClass::Pydantic,
        )?);
    }
    Ok(Duration::new(
        int(value.remaining_days()),
        int(value.remaining_seconds()),
        int(value.microseconds()),
        z,
        int(value.minutes()),
        int(value.hours()),
        int(value.weeks()),
        value.years(),
        value.months(),
        DurClass::Pydantic,
    )?)
}

/// The type validation of a `pydantic_extra_types` `Date` field of a date.
fn date_field(value: &Date) -> std::result::Result<Date, PyError> {
    Date::new(
        value.year,
        i64::from(value.month),
        i64::from(value.day),
        DateClass::Pydantic,
    )
}

impl TimeWindow {
    /// `TimeWindow(**fields)` for typed fields: pydantic's validation in its order
    /// (`start_time`, `duration`, `end_time`, `day_of_week`, `date`, `month`, `locale`,
    /// then `validate_day_of_week_with_locale`). `process_day_names` is
    /// `calendar.day_name` of the process (its `LC_TIME` locale; [`C_DAY_NAMES`] in the C
    /// locale).
    ///
    /// # Errors
    ///
    /// The first failure, see [`InitError`]; before all others a `NotImplementedError`
    /// at `start_time`, `end_time` or `date` for fields that no Python value holds.
    pub fn new(
        init: TimeWindowInit,
        process_day_names: &[&str; 7],
    ) -> std::result::Result<Self, InitError> {
        let (mut window, collected) = Self::fields(init)?;
        collected.finish()?;
        window
            .validate_day_of_week_with_locale(process_day_names)
            .map_err(|e| InitError::raised(None, e))?;
        Ok(window)
    }

    /// The field validation of [`TimeWindow::new`], without the model validator.
    fn fields(init: TimeWindowInit) -> std::result::Result<(Self, Collected), InitError> {
        check_time(&init.start_time).map_err(|e| InitError::raised(Some("start_time"), e))?;
        if let Some(t) = &init.end_time {
            check_time(t).map_err(|e| InitError::raised(Some("end_time"), e))?;
        }
        if let Some(d) = &init.date {
            check_date(d).map_err(|e| InitError::raised(Some("date"), e))?;
        }
        if let Some(value) = &init.duration {
            check_input(value).map_err(|e| InitError::raised(Some("duration"), e))?;
        }
        let mut collected = Collected::default();
        let start_time = collected
            .field(
                "start_time",
                time_field(&init.start_time).map_err(Error::from),
            )?
            .unwrap_or_else(|| init.start_time.clone());
        let duration = match &init.duration {
            None => zero_duration(),
            Some(value) => collected
                .field(
                    "duration",
                    Self::transform_to_duration(value).and_then(|d| pydantic_duration(&d)),
                )?
                .unwrap_or_else(zero_duration),
        };
        let end_time = match &init.end_time {
            None => None,
            Some(t) => collected.field("end_time", time_field(t).map_err(Error::from))?,
        };
        let date = match &init.date {
            None => None,
            Some(d) => collected.field("date", date_field(d).map_err(Error::from))?,
        };
        if let Some(month) = init.month {
            if month < 1 {
                collected.constraint("month", Constraint::GreaterThanEqual("1"));
            } else if month > 12 {
                collected.constraint("month", Constraint::LessThanEqual("12"));
            }
        }
        let window = Self {
            start_time,
            duration,
            end_time,
            day_of_week: init.day_of_week,
            date,
            month: init.month,
            locale: init.locale,
        };
        Ok((window, collected))
    }

    /// `TimeWindow.require_naive_time(value)`: an aware time loses its zone and keeps its
    /// clock (`replace(tzinfo=None)`: pendulum's `replace` builds a new time of the class
    /// with fold 0, the standard library's keeps the fold).
    pub fn require_naive_time(value: Option<Time>) -> Option<Time> {
        let value = value?;
        if value.tz.is_none() {
            return Some(value);
        }
        if value.class == TimeClass::Stdlib {
            return Some(Time { tz: None, ..value });
        }
        Some(value.with_tz(None))
    }

    /// `TimeWindow.transform_to_duration(value)`: `to_duration(value)`.
    ///
    /// # Errors
    ///
    /// The errors of `to_duration`.
    pub fn transform_to_duration(value: &Input) -> Result<Duration> {
        check_input(value)?;
        match datetimeutil::to_duration(value, &Input::None)? {
            Formatted::Value(d) => Ok(d),
            Formatted::Text(_) => Err(Error::new(
                Kind::NotImplementedError,
                "to_duration without as_string returned a string",
            )),
        }
    }

    /// `TimeWindow.validate_day_of_week_with_locale(self)` (the model validator): an int
    /// must lie in 0 to 6; a name is looked up in `process_day_names` (`calendar.day_name`
    /// of the process), lowered, and then in the wide day names of `locale`
    /// (`babel.dates.get_day_names`), and becomes its index.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the reference; the errors of [`babel::day_names`]
    /// (`ValueError` of a malformed locale, `UnknownLocaleError`).
    pub fn validate_day_of_week_with_locale(
        &mut self,
        process_day_names: &[&str; 7],
    ) -> Result<()> {
        let Some(day) = &self.day_of_week else {
            return Ok(());
        };
        let name = match day {
            DayOfWeek::Int(i) => {
                if !(0 <= *i && *i <= 6) {
                    return Err(Error::value(
                        "day_of_week must be in 0 (Monday) to 6 (Sunday)",
                    ));
                }
                return Ok(());
            }
            DayOfWeek::Str(name) => name.clone(),
        };
        // `{name.lower(): i for i, name in ...}`: the last of equal keys wins.
        let index_of = |names: &[&str; 7], value: &str| {
            (0..7).rev().find(|&i| pystr::lower(names[i]) == value)
        };
        let lowercase_value = pystr::lower(&name);
        if let Some(i) = index_of(process_day_names, &lowercase_value) {
            self.day_of_week = Some(DayOfWeek::Int(i as i64));
            return Ok(());
        }
        if let Some(locale) = self.locale.as_deref().filter(|l| !l.is_empty()) {
            let localized = babel::day_names(locale)?;
            if let Some(i) = index_of(&localized, &lowercase_value) {
                self.day_of_week = Some(DayOfWeek::Int(i as i64));
                return Ok(());
            }
        }
        let locale = self.locale.as_deref().unwrap_or("None");
        Err(Error::value(format!(
            "Invalid weekday name '{name}' for locale '{locale}'. Expected English names \
             (monday\u{2013}sunday) or localized names."
        )))
    }

    /// `TimeWindow.serialize_duration(value)`: `"PT0S"` for no seconds, else `str(value)`.
    ///
    /// # Errors
    ///
    /// The errors of `str()` of the ends of an `Interval`.
    pub fn serialize_duration(value: &Duration) -> Result<String> {
        check_duration(value)?;
        if value.total_seconds() == 0.0 {
            return Ok("PT0S".to_owned());
        }
        if let Some(interval) = &value.interval {
            // `Interval.__str__` is its `__repr__`.
            let end = |end: &IntervalEnd| -> Result<String> {
                Ok(match end {
                    IntervalEnd::DateTime(dt) => dt.str()?,
                    IntervalEnd::Date(d) => d.isoformat(),
                })
            };
            return Ok(format!(
                "<Interval [{} -> {}]>",
                end(&interval.start)?,
                end(&interval.end)?
            ));
        }
        Ok(value.str())
    }

    /// The time and date fields of the window are those of Python values (see
    /// [`check_datetime`]).
    fn check_fields(&self) -> Result<()> {
        check_time(&self.start_time)?;
        if let Some(t) = &self.end_time {
            check_time(t)?;
        }
        if let Some(d) = &self.date {
            check_date(d)?;
        }
        check_duration(&self.duration)
    }

    /// `_window_start_end(reference_date)`: the start and the exclusive end of the window
    /// on the day of `reference_date`.
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic; `NotImplementedError` for fields of the window
    /// or of `reference_date` that no Python value holds.
    pub fn window_start_end(&self, reference_date: &DateTime) -> Result<(DateTime, DateTime)> {
        self.check_fields()?;
        check_datetime(reference_date)?;
        let start_day = start_of_day(reference_date)?;
        let start = replace_clock(&start_day, &self.start_time)?;
        let duration_end = plus(&start, &self.duration)?;
        let Some(end_time) = &self.end_time else {
            return Ok((start, duration_end));
        };
        let clock = |t: &Time| (t.hour, t.minute, t.second, t.microsecond);
        let end_day = if clock(end_time) <= clock(&self.start_time) {
            add_days(&start_day, 1)?
        } else {
            start_day
        };
        let explicit_end = replace_clock(&end_day, end_time)?;
        let end = if difference(&explicit_end, &duration_end)?.total_seconds() > 0.0 {
            explicit_end
        } else {
            duration_end
        };
        Ok((start, end))
    }

    /// `_matches_start_date(start_date)`: the date, weekday and month restrictions.
    ///
    /// # Errors
    ///
    /// `AttributeError` for the weekday of a `datetime.datetime`; `NotImplementedError`
    /// for fields of the window or of `start_date` that no Python value holds.
    pub fn matches_start_date(&self, start_date: &DateTime) -> Result<bool> {
        self.check_fields()?;
        check_datetime(start_date)?;
        if let Some(date) = &self.date
            && start_date.date() != *date
        {
            return Ok(false);
        }
        if let Some(day) = &self.day_of_week {
            let weekday = i64::from(day_of_week(start_date)?);
            // A weekday never equals a string.
            if !matches!(day, DayOfWeek::Int(i) if *i == weekday) {
                return Ok(false);
            }
        }
        if let Some(month) = self.month
            && i64::from(start_date.n.month) != month
        {
            return Ok(false);
        }
        Ok(true)
    }

    /// `contains(date_time, duration)`: whether `date_time` (and `duration` after it) lies
    /// in a window that starts on this day or on one of the days before.
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic; `NotImplementedError` for fields of the window
    /// or of `date_time` that no Python value holds.
    pub fn contains(&self, date_time: &DateTime, duration: Option<&Duration>) -> Result<bool> {
        self.check_fields()?;
        check_datetime(date_time)?;
        check_opt_duration(duration)?;
        let current_day = start_of_day(date_time)?;
        let days = ceil(self.duration.total_seconds() / 86400.0)? + 1;
        let days_back = if days > 1 { days } else { 1 };
        for offset in 0..=days_back {
            let start_day = subtract_days(&current_day, offset)?;
            if !self.matches_start_date(&start_day)? {
                continue;
            }
            let (start, end) = self.window_start_end(&start_day)?;
            if difference(date_time, &start)?.total_seconds() < 0.0
                || difference(&end, date_time)?.total_seconds() <= 0.0
            {
                continue;
            }
            if let Some(duration) = duration
                && difference(&plus(date_time, duration)?, &end)?.total_seconds() > 0.0
            {
                continue;
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// `earliest_start_time(duration, reference_date)`: the window start if `duration`
    /// fits; `reference_date` `None` is `pendulum.today()`.
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic.
    pub fn earliest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>> {
        self.check_fields()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        if !self.matches_start_date(&reference_date)? {
            return Ok(None);
        }
        let (window_start, window_end) = self.window_start_end(&reference_date)?;
        if difference(&plus(&window_start, duration)?, &window_end)?.total_seconds() > 0.0 {
            return Ok(None);
        }
        Ok(Some(window_start))
    }

    /// `latest_start_time(duration, reference_date)`.
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic.
    pub fn latest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>> {
        self.check_fields()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        if !self.matches_start_date(&reference_date)? {
            return Ok(None);
        }
        let (window_start, window_end) = self.window_start_end(&reference_date)?;
        if duration_gt(duration, &difference(&window_end, &window_start)?) {
            return Ok(None);
        }
        let latest_start = minus(&window_end, duration)?;
        if difference(&latest_start, &window_start)?.total_seconds() < 0.0 {
            return Ok(None);
        }
        Ok(Some(latest_start))
    }

    /// `can_fit_duration(duration, reference_date)`.
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic.
    pub fn can_fit_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<bool> {
        self.check_fields()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        Ok(self
            .earliest_start_time(duration, reference_date)?
            .is_some())
    }

    /// `available_duration(reference_date)`: `window_end - window_start` (an `Interval`,
    /// a `timedelta` for standard-library date-times).
    ///
    /// # Errors
    ///
    /// Errors of the date-time arithmetic.
    pub fn available_duration(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<Duration>> {
        self.check_fields()?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        if !self.matches_start_date(&reference_date)? {
            return Ok(None);
        }
        let (window_start, window_end) = self.window_start_end(&reference_date)?;
        Ok(Some(difference(&window_end, &window_start)?))
    }
}

/// A window of a sequence: a `TimeWindow` or one of its subclasses.
pub trait AsWindow {
    /// The `TimeWindow` part.
    fn window(&self) -> &TimeWindow;
}

impl AsWindow for TimeWindow {
    fn window(&self) -> &TimeWindow {
        self
    }
}

// ---------------------------------------------------------------- ValueTimeWindow

/// `ValueTimeWindow`: a `TimeWindow` with an optional `value` (at least 0).
#[derive(Clone, Debug)]
pub struct ValueTimeWindow {
    /// The fields of `TimeWindow`.
    pub window: TimeWindow,
    /// `value`, default `None`.
    pub value: Option<f64>,
}

impl ValueTimeWindow {
    /// `ValueTimeWindow(**fields, value=value)`: the fields of [`TimeWindow::new`], then
    /// `value` (`ge=0`: NaN and negative values fail, `-0.0` passes), then the model
    /// validator.
    ///
    /// # Errors
    ///
    /// The first failure, see [`InitError`]; before all others a `NotImplementedError`
    /// at `start_time`, `end_time` or `date` for fields that no Python value holds.
    pub fn new(
        init: TimeWindowInit,
        value: Option<f64>,
        process_day_names: &[&str; 7],
    ) -> std::result::Result<Self, InitError> {
        let (mut window, mut collected) = TimeWindow::fields(init)?;
        if let Some(v) = value
            && (v.is_nan() || v < 0.0)
        {
            collected.constraint("value", Constraint::GreaterThanEqual("0"));
        }
        collected.finish()?;
        window
            .validate_day_of_week_with_locale(process_day_names)
            .map_err(|e| InitError::raised(None, e))?;
        Ok(Self { window, value })
    }
}

impl Deref for ValueTimeWindow {
    type Target = TimeWindow;

    fn deref(&self) -> &TimeWindow {
        &self.window
    }
}

impl DerefMut for ValueTimeWindow {
    fn deref_mut(&mut self) -> &mut TimeWindow {
        &mut self.window
    }
}

impl AsWindow for ValueTimeWindow {
    fn window(&self) -> &TimeWindow {
        &self.window
    }
}

// ---------------------------------------------------------------- TimeWindowSequence

/// `TimeWindowSequence[W]`: a list of windows.
#[derive(Clone, Debug)]
pub struct TimeWindowSequence<W = TimeWindow> {
    /// `windows`, default empty.
    pub windows: Vec<W>,
}

impl<W> Default for TimeWindowSequence<W> {
    fn default() -> Self {
        Self {
            windows: Vec::new(),
        }
    }
}

/// `min(items)` (`item < best` replaces) or `max(items)` (`item > best`), of a list that
/// is not empty.
fn extreme(items: Vec<DateTime>, replace: Ordering) -> Result<Option<DateTime>> {
    let mut items = items.into_iter();
    let Some(mut best) = items.next() else {
        return Ok(None);
    };
    for item in items {
        if item.py_cmp(&best)? == replace {
            best = item;
        }
    }
    Ok(Some(best))
}

/// A list index of Python (negative from the end), `None` outside the list.
fn list_index(index: i64, len: usize) -> Option<usize> {
    let len = i64::try_from(len).ok()?;
    let i = if index < 0 { index + len } else { index };
    (0 <= i && i < len)
        .then(|| usize::try_from(i).ok())
        .flatten()
}

/// `(int, DateTime) < (int, DateTime)` of the sort keys of `sort_windows_by_start_time`:
/// `None` is `(1, reference_date)` (one object, so equal to itself), `Some(t)` is `(0, t)`.
fn key_lt(a: Option<&DateTime>, b: Option<&DateTime>) -> Result<bool> {
    Ok(match (a, b) {
        (Some(_), None) => true,
        (None, _) => false,
        (Some(x), Some(y)) => !x.eq(y)? && x.py_cmp(y)? == Ordering::Less,
    })
}

impl<W: AsWindow> TimeWindowSequence<W> {
    /// A sequence of the windows.
    pub fn new(windows: Vec<W>) -> Self {
        Self { windows }
    }

    /// `len(sequence)`.
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// `not sequence.windows`.
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// `iter(sequence)`.
    pub fn iter(&self) -> std::slice::Iter<'_, W> {
        self.windows.iter()
    }

    /// `sequence[index]`.
    ///
    /// # Errors
    ///
    /// `IndexError("list index out of range")`.
    pub fn get(&self, index: i64) -> Result<&W> {
        list_index(index, self.windows.len())
            .map(|i| &self.windows[i])
            .ok_or_else(|| Error::new(Kind::IndexError, "list index out of range"))
    }

    /// The fields of every window are those of Python values (see [`check_datetime`]).
    fn check_windows(&self) -> Result<()> {
        self.windows
            .iter()
            .try_for_each(|window| window.window().check_fields())
    }

    /// `contains(date_time, duration)`: any window contains it.
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn contains(&self, date_time: &DateTime, duration: Option<&Duration>) -> Result<bool> {
        self.check_windows()?;
        check_datetime(date_time)?;
        check_opt_duration(duration)?;
        for window in &self.windows {
            if window.window().contains(date_time, duration)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `earliest_start_time(duration, reference_date)`: the smallest of the windows.
    ///
    /// # Errors
    ///
    /// Errors of the windows and of the comparison.
    pub fn earliest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>> {
        self.check_windows()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        if self.windows.is_empty() {
            return Ok(None);
        }
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut times = Vec::new();
        for window in &self.windows {
            if let Some(t) = window
                .window()
                .earliest_start_time(duration, Some(&reference_date))?
            {
                times.push(t);
            }
        }
        extreme(times, Ordering::Less)
    }

    /// `latest_start_time(duration, reference_date)`: the largest of the windows.
    ///
    /// # Errors
    ///
    /// Errors of the windows and of the comparison.
    pub fn latest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>> {
        self.check_windows()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        if self.windows.is_empty() {
            return Ok(None);
        }
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut times = Vec::new();
        for window in &self.windows {
            if let Some(t) = window
                .window()
                .latest_start_time(duration, Some(&reference_date))?
            {
                times.push(t);
            }
        }
        extreme(times, Ordering::Greater)
    }

    /// `can_fit_duration(duration, reference_date)`: any window fits it (each window reads
    /// the clock itself for `None`).
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn can_fit_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<bool> {
        self.check_windows()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        for window in &self.windows {
            if window.window().can_fit_duration(duration, reference_date)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `available_duration(reference_date)`: the sum of the windows that apply.
    ///
    /// # Errors
    ///
    /// Errors of the windows and of the sum.
    pub fn available_duration(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<Duration>> {
        self.check_windows()?;
        check_reference(reference_date)?;
        if self.windows.is_empty() {
            return Ok(None);
        }
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut durations = Vec::new();
        for window in &self.windows {
            if let Some(d) = window.window().available_duration(Some(&reference_date))? {
                durations.push(d);
            }
        }
        if durations.is_empty() {
            return Ok(None);
        }
        let mut total = zero_duration();
        for d in &durations {
            total = duration_sum(&total, d)?;
        }
        Ok(Some(total))
    }

    /// `get_applicable_windows(reference_date)`: the windows (the same objects) whose
    /// available duration is not `None`.
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn get_applicable_windows(&self, reference_date: Option<&DateTime>) -> Result<Vec<&W>> {
        self.check_windows()?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut out = Vec::new();
        for window in &self.windows {
            if window
                .window()
                .available_duration(Some(&reference_date))?
                .is_some()
            {
                out.push(window);
            }
        }
        Ok(out)
    }

    /// `find_windows_for_duration(duration, reference_date)`: the windows that fit it.
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn find_windows_for_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<&W>> {
        self.check_windows()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut out = Vec::new();
        for window in &self.windows {
            if window
                .window()
                .can_fit_duration(duration, Some(&reference_date))?
            {
                out.push(window);
            }
        }
        Ok(out)
    }

    /// `get_all_possible_start_times(duration, reference_date)`: `(earliest, latest,
    /// window)` of each window that has both.
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn get_all_possible_start_times(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<(DateTime, DateTime, &W)>> {
        self.check_windows()?;
        check_duration(duration)?;
        check_reference(reference_date)?;
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let mut out = Vec::new();
        for window in &self.windows {
            let earliest = window
                .window()
                .earliest_start_time(duration, Some(&reference_date))?;
            let latest = window
                .window()
                .latest_start_time(duration, Some(&reference_date))?;
            if let (Some(earliest), Some(latest)) = (earliest, latest) {
                out.push((earliest, latest, window));
            }
        }
        Ok(out)
    }

    /// `TimeWindowSequence.to_array(start_datetime, end_datetime, interval, dropna,
    /// boundary, align_to_interval)`: 1.0 for every step of the grid that a window
    /// contains, else 0.0 (`dropna` has no effect).
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for fields of `start_datetime` or `end_datetime` that no
    /// Python value holds; `ValueError` for a `boundary` other than `"context"`, errors of
    /// the windows and of the date-time arithmetic; `MemoryError` for a grid of more than 2^32 values (the
    /// memory bound of `eos_numeric`) and for an interval that does not advance the grid
    /// (0 seconds, or one that rounds to 0 microseconds) over a range that is not empty, with
    /// which the reference never returns.
    pub fn to_array(
        &self,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
        dropna: bool,
        boundary: &str,
        align_to_interval: bool,
    ) -> Result<Vec<f64>> {
        let grid = Grid {
            start_datetime,
            end_datetime,
            interval,
            boundary,
            align_to_interval,
        };
        self.to_array_within(&grid, dropna, MAX_GRID_VALUES)
    }

    /// [`Self::to_array`] with at most `limit` values.
    fn to_array_within(&self, grid: &Grid<'_>, dropna: bool, limit: u64) -> Result<Vec<f64>> {
        let _ = dropna;
        self.check_windows()?;
        grid.walk(limit, |current| {
            Ok(Some(if self.contains(current, None)? {
                1.0
            } else {
                0.0
            }))
        })
    }

    /// `TimeWindowSequence.to_series(...)` up to the `pd.Series` it returns: the
    /// `timestamps` of its index and the `values`, those of [`Self::to_array`].
    ///
    /// # Errors
    ///
    /// As [`Self::to_array`].
    // WAITING (eos-pandas-time): `pd.Series(values, index=pd.DatetimeIndex(timestamps),
    // dtype=np.float64)`.
    pub fn to_series(
        &self,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
        dropna: bool,
        boundary: &str,
        align_to_interval: bool,
    ) -> Result<(Vec<DateTime>, Vec<f64>)> {
        let _ = dropna;
        self.check_windows()?;
        context_grid(
            start_datetime,
            end_datetime,
            interval,
            boundary,
            align_to_interval,
            |current| {
                Ok(Some(if self.contains(current, None)? {
                    1.0
                } else {
                    0.0
                }))
            },
        )
    }

    /// `add_window(window)`.
    pub fn add_window(&mut self, window: W) {
        self.windows.push(window);
    }

    /// `remove_window(index)`: `windows.pop(index)`.
    ///
    /// # Errors
    ///
    /// `IndexError("pop from empty list")`, `IndexError("pop index out of range")`.
    pub fn remove_window(&mut self, index: i64) -> Result<W> {
        if self.windows.is_empty() {
            return Err(Error::new(Kind::IndexError, "pop from empty list"));
        }
        let i = list_index(index, self.windows.len())
            .ok_or_else(|| Error::new(Kind::IndexError, "pop index out of range"))?;
        Ok(self.windows.remove(i))
    }

    /// `clear_windows()`.
    pub fn clear_windows(&mut self) {
        self.windows.clear();
    }

    /// `sort_windows_by_start_time(reference_date)`: a stable sort by the earliest start of
    /// a zero duration; windows that do not apply go to the end.
    ///
    /// The keys are computed first, in the order of the windows (an error leaves the list
    /// as it is, as `list.sort` does for its key function). The keys of a call all come
    /// from one `reference_date`, so they are ordered consistently, and every stable sort
    /// gives the order of `list.sort`.
    ///
    /// # Errors
    ///
    /// Errors of the windows and of the comparison of the keys.
    pub fn sort_windows_by_start_time(&mut self, reference_date: Option<&DateTime>) -> Result<()> {
        self.check_windows()?;
        check_reference(reference_date)?;
        if self.windows.is_empty() {
            return Ok(());
        }
        let reference_date = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        let zero = zero_duration();
        let mut keys = Vec::with_capacity(self.windows.len());
        for window in &self.windows {
            keys.push(
                window
                    .window()
                    .earliest_start_time(&zero, Some(&reference_date))?,
            );
        }
        let mut order: Vec<usize> = (0..self.windows.len()).collect();
        let mut failure = None;
        order.sort_by(|&a, &b| {
            let lt = |x: usize, y: usize| key_lt(keys[x].as_ref(), keys[y].as_ref());
            match (lt(a, b), lt(b, a)) {
                (Ok(true), _) => Ordering::Less,
                (Ok(false), Ok(true)) => Ordering::Greater,
                (Ok(false), Ok(false)) => Ordering::Equal,
                (Err(e), _) | (_, Err(e)) => {
                    failure.get_or_insert(e);
                    Ordering::Equal
                }
            }
        });
        if let Some(e) = failure {
            return Err(e);
        }
        let mut slots: Vec<Option<W>> = self.windows.drain(..).map(Some).collect();
        self.windows = order.into_iter().filter_map(|i| slots[i].take()).collect();
        Ok(())
    }
}

// ---------------------------------------------------------------- ValueTimeWindowSequence

/// `ValueTimeWindowSequence`: a sequence of [`ValueTimeWindow`]s. The methods of
/// `TimeWindowSequence` are those of its [`TimeWindowSequence`] (`Deref`); `to_array` is
/// its own, as in the reference.
#[derive(Clone, Debug, Default)]
pub struct ValueTimeWindowSequence {
    /// The sequence.
    pub sequence: TimeWindowSequence<ValueTimeWindow>,
}

impl Deref for ValueTimeWindowSequence {
    type Target = TimeWindowSequence<ValueTimeWindow>;

    fn deref(&self) -> &Self::Target {
        &self.sequence
    }
}

impl DerefMut for ValueTimeWindowSequence {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sequence
    }
}

impl ValueTimeWindowSequence {
    /// A sequence of the windows.
    pub fn new(windows: Vec<ValueTimeWindow>) -> Self {
        Self {
            sequence: TimeWindowSequence::new(windows),
        }
    }

    /// `get_value_for_datetime(dt)`: `window.value or 0.0` of the first window that
    /// contains `dt`, else 0.0.
    ///
    /// # Errors
    ///
    /// Errors of the windows.
    pub fn get_value_for_datetime(&self, dt: &DateTime) -> Result<f64> {
        self.check_windows()?;
        check_datetime(dt)?;
        for window in &self.windows {
            if window.contains(dt, None)? {
                return Ok(match window.value {
                    Some(v) if v != 0.0 => v,
                    _ => 0.0,
                });
            }
        }
        Ok(0.0)
    }

    /// `ValueTimeWindowSequence.to_array(...)`: the value of the first window that
    /// contains a step, 0.0 where none does; a window without a value gives NaN, or no
    /// element at all with `dropna`.
    ///
    /// # Errors
    ///
    /// As [`TimeWindowSequence::to_array`].
    pub fn to_array(
        &self,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
        dropna: bool,
        boundary: &str,
        align_to_interval: bool,
    ) -> Result<Vec<f64>> {
        let grid = Grid {
            start_datetime,
            end_datetime,
            interval,
            boundary,
            align_to_interval,
        };
        self.to_array_within(&grid, dropna, MAX_GRID_VALUES)
    }

    /// [`Self::to_array`] with at most `limit` values.
    fn to_array_within(&self, grid: &Grid<'_>, dropna: bool, limit: u64) -> Result<Vec<f64>> {
        self.check_windows()?;
        grid.walk(limit, |current| {
            let mut matched = None;
            for window in &self.windows {
                if window.contains(current, None)? {
                    matched = Some(window.value);
                    break;
                }
            }
            Ok(match matched {
                None => Some(0.0),
                Some(None) if dropna => None,
                Some(None) => Some(f64::NAN),
                Some(Some(v)) => Some(v),
            })
        })
    }

    /// `ValueTimeWindowSequence.to_series(...)` up to the `pd.Series` it returns: the
    /// `timestamps` of its index and the `values`, those of [`Self::to_array`] (a step
    /// that `dropna` drops has no timestamp).
    ///
    /// # Errors
    ///
    /// As [`Self::to_array`].
    // WAITING (eos-pandas-time): `pd.Series(result, index=pd.DatetimeIndex(timestamps),
    // dtype=np.float64)`.
    pub fn to_series(
        &self,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
        dropna: bool,
        boundary: &str,
        align_to_interval: bool,
    ) -> Result<(Vec<DateTime>, Vec<f64>)> {
        self.check_windows()?;
        context_grid(
            start_datetime,
            end_datetime,
            interval,
            boundary,
            align_to_interval,
            |current| {
                let mut matched = None;
                for window in &self.windows {
                    if window.contains(current, None)? {
                        matched = Some(window.value);
                        break;
                    }
                }
                Ok(match matched {
                    None => Some(0.0),
                    Some(None) if dropna => None,
                    Some(None) => Some(f64::NAN),
                    Some(Some(v)) => Some(v),
                })
            },
        )
    }
}

// ---------------------------------------------------------------- CycleTimeWindowSequence

/// A cycle index, `int(window.value)`: an `i64`, or the integral float itself where the
/// int needs more than 64 bits (every float from `2**63` on is an int).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cycle {
    /// An int of 64 bits.
    Int(i64),
    /// An int beyond 64 bits: the float it was made of.
    Big(f64),
}

impl Cycle {
    /// `int(value)`.
    ///
    /// # Errors
    ///
    /// `ValueError("cannot convert float NaN to integer")`, `OverflowError("cannot
    /// convert float infinity to integer")`.
    pub fn of(value: f64) -> Result<Self> {
        if value.is_nan() {
            return Err(Error::value("cannot convert float NaN to integer"));
        }
        if value.is_infinite() {
            return Err(Error::new(
                Kind::OverflowError,
                "cannot convert float infinity to integer",
            ));
        }
        Ok(py::int(value).map_or(Cycle::Big(value), Cycle::Int))
    }

    /// The order of Python ints.
    pub fn order(self, other: Cycle) -> Ordering {
        match (self, other) {
            (Cycle::Int(a), Cycle::Int(b)) => a.cmp(&b),
            (Cycle::Big(a), Cycle::Big(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
            (Cycle::Big(a), Cycle::Int(_)) => {
                if a > 0.0 {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
            (Cycle::Int(_), Cycle::Big(b)) => {
                if b > 0.0 {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
        }
    }
}

/// `CycleTimeWindowSequence`: value windows whose values are cycle indices. The methods of
/// `ValueTimeWindowSequence` are those of its [`ValueTimeWindowSequence`] (`Deref`).
#[derive(Clone, Debug, Default)]
pub struct CycleTimeWindowSequence {
    /// The sequence.
    pub sequence: ValueTimeWindowSequence,
}

impl Deref for CycleTimeWindowSequence {
    type Target = ValueTimeWindowSequence;

    fn deref(&self) -> &Self::Target {
        &self.sequence
    }
}

impl DerefMut for CycleTimeWindowSequence {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sequence
    }
}

impl CycleTimeWindowSequence {
    /// A sequence of the windows.
    pub fn new(windows: Vec<ValueTimeWindow>) -> Self {
        Self {
            sequence: ValueTimeWindowSequence::new(windows),
        }
    }

    /// `{int(w.value) for w in windows if w.value is not None}`, in the order of the
    /// windows.
    fn cycle_set(&self) -> Result<Vec<Cycle>> {
        let mut cycles: Vec<Cycle> = Vec::new();
        for window in &self.windows {
            if let Some(v) = window.value {
                let cycle = Cycle::of(v)?;
                if !cycles.contains(&cycle) {
                    cycles.push(cycle);
                }
            }
        }
        Ok(cycles)
    }

    /// `cycle_indices()`: the distinct `int(value)`, sorted. They need not be consecutive:
    /// the cycle with the lowest index runs first.
    ///
    /// # Errors
    ///
    /// The errors of `int()` (an infinite value).
    pub fn cycle_indices(&self) -> Result<Vec<Cycle>> {
        self.check_windows()?;
        let mut cycles = self.cycle_set()?;
        cycles.sort_by(|a, b| a.order(*b));
        Ok(cycles)
    }

    /// `num_cycles()`: the number of distinct `int(value)`.
    ///
    /// # Errors
    ///
    /// The errors of `int()` (an infinite value).
    pub fn num_cycles(&self) -> Result<usize> {
        Ok(self.cycle_indices()?.len())
    }

    /// `cycle_windows(position)`: the places in `windows` of the windows of the cycle at
    /// `position` of [`Self::cycle_indices`], none if there is no such cycle.
    ///
    /// # Errors
    ///
    /// The errors of `int()` (an infinite value).
    pub fn cycle_windows(&self, position: i64) -> Result<Vec<usize>> {
        let indices = self.cycle_indices()?;
        let Some(cycle) = usize::try_from(position).ok().and_then(|p| indices.get(p)) else {
            return Ok(Vec::new());
        };
        let mut places = Vec::new();
        for (place, window) in self.windows.iter().enumerate() {
            if let Some(value) = window.value
                && Cycle::of(value)? == *cycle
            {
                places.push(place);
            }
        }
        Ok(places)
    }

    /// `cycle_to_array(cycle, start_datetime, end_datetime, interval, dropna, boundary,
    /// align_to_interval)`: the coverage of the windows of `cycle` (`dropna` and
    /// `boundary` have no effect).
    ///
    /// # Errors
    ///
    /// The errors of `int()` of the values, then those of
    /// [`TimeWindowSequence::to_array`].
    #[allow(clippy::too_many_arguments)]
    pub fn cycle_to_array(
        &self,
        cycle: Cycle,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
        dropna: bool,
        boundary: &str,
        align_to_interval: bool,
    ) -> Result<Vec<f64>> {
        self.check_windows()?;
        check_datetime(start_datetime)?;
        check_datetime(end_datetime)?;
        check_duration(interval)?;
        let _ = (dropna, boundary);
        if interval.total_seconds() <= 0.0 {
            return Ok(Vec::new());
        }
        let mut windows = Vec::new();
        for window in &self.windows {
            if let Some(v) = window.value
                && Cycle::of(v)? == cycle
            {
                windows.push(window.clone());
            }
        }
        TimeWindowSequence::new(windows).to_array(
            start_datetime,
            end_datetime,
            interval,
            true,
            "context",
            align_to_interval,
        )
    }

    /// `cycles_to_matrix(start_datetime, end_datetime, interval)`: the sorted cycles and a
    /// matrix of one row per cycle (`matrix[row] = cycle_to_array(...)`, which numpy
    /// broadcasts from one element).
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for fields of `start_datetime` or `end_datetime` that no
    /// Python value holds; the errors of the floor, of `int()`, of `np.zeros` (`negative dimensions are not
    /// allowed` for an end before the start), of the rows, and `ValueError("could not
    /// broadcast input array from shape (n,) into shape (steps,)")`.
    pub fn cycles_to_matrix(
        &self,
        start_datetime: &DateTime,
        end_datetime: &DateTime,
        interval: &Duration,
    ) -> Result<(Vec<Cycle>, NdArray<f64>)> {
        self.check_windows()?;
        check_datetime(start_datetime)?;
        check_datetime(end_datetime)?;
        check_duration(interval)?;
        let interval_s = interval.total_seconds();
        let start = if interval_s > 0.0 {
            floor_to_interval(start_datetime, interval_s)?
        } else {
            start_datetime.clone()
        };
        let cycles = self.cycle_indices()?;
        let steps = if interval_s > 0.0 {
            ceil(difference(end_datetime, &start)?.total_seconds() / interval_s)?
        } else {
            0
        };
        let rows = i128::try_from(cycles.len()).unwrap_or(i128::MAX);
        let mut matrix = NdArray::try_filled_signed(&[rows, i128::from(steps)], 0.0)?;
        let width = matrix.shape()[1];
        for (row, cycle) in cycles.iter().enumerate() {
            let values = self.cycle_to_array(
                *cycle,
                &start,
                end_datetime,
                interval,
                true,
                "context",
                false,
            )?;
            let target = &mut matrix.as_mut_slice()[row * width..(row + 1) * width];
            if values.len() == width {
                target.copy_from_slice(&values);
            } else if values.len() == 1 {
                target.fill(values[0]);
            } else {
                return Err(Error::value(format!(
                    "could not broadcast input array from shape ({},) into shape ({width},)",
                    values.len()
                )));
            }
        }
        Ok((cycles, matrix))
    }
}

#[cfg(test)]
mod tests {
    use eos_time::datetime::{DateTime, DtClass, Naive, Time, TimeClass};
    use eos_time::duration::Duration;
    use eos_time::error::Kind;
    use eos_time::timedelta::TimeDelta;

    use eos_time::datetime::{Date, DateClass};
    use eos_time::datetimeutil::Input;

    use eos_time::duration::IntervalEnd;

    use super::{
        C_DAY_NAMES, Cycle, CycleTimeWindowSequence, DayOfWeek, Failure, Grid, MAX_GRID_VALUES,
        TimeWindow, TimeWindowInit, TimeWindowSequence, ValueTimeWindow, ValueTimeWindowSequence,
    };
    use crate::Error;

    fn naive(hour: u32) -> DateTime {
        let n = Naive::new(2024, 6, 15, i64::from(hour), 0, 0, 0).expect("a valid date-time");
        DateTime::new(n, 0, None, DtClass::Pendulum)
    }

    fn sequence() -> TimeWindowSequence {
        let start = Time::new(8, 0, 0, 0, None, TimeClass::Eos).expect("a valid time");
        let window = TimeWindow::new(TimeWindowInit::new(start), &C_DAY_NAMES).expect("a window");
        TimeWindowSequence::new(vec![window])
    }

    fn kind(error: &Error) -> Option<Kind> {
        match error {
            Error::Py(e) => Some(e.kind),
            _ => None,
        }
    }

    /// The reference never ends for a grid that does not advance: a `MemoryError` at once.
    #[test]
    fn zero_interval_over_a_range_is_a_memory_error() {
        let zero = Duration::timedelta(TimeDelta::ZERO);
        let outcome = sequence().to_array(&naive(0), &naive(1), &zero, true, "context", true);
        let error = outcome.expect_err("no array");
        assert_eq!(kind(&error), Some(Kind::MemoryError));
    }

    fn micro_grid_values(dropna: bool, limit: u64, value_window: bool) -> Result<Vec<f64>, Error> {
        let start = naive(0);
        let mut n = start.n;
        n.microsecond += 4;
        let end = DateTime::new(n, 0, None, DtClass::Pendulum);
        let interval = Duration::timedelta(TimeDelta::from_microseconds(1).expect("1 µs"));
        let grid = Grid {
            start_datetime: &start,
            end_datetime: &end,
            interval: &interval,
            boundary: "context",
            align_to_interval: false,
        };
        let midnight = Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time");
        // A whole day: `end_time` 00:00 after `start_time` 00:00.
        let mut day = TimeWindowInit::new(midnight.clone());
        day.end_time = Some(midnight);
        if value_window {
            let window = ValueTimeWindow::new(day, None, &C_DAY_NAMES).expect("a window");
            ValueTimeWindowSequence::new(vec![window]).to_array_within(&grid, dropna, limit)
        } else {
            let window = TimeWindow::new(day, &C_DAY_NAMES).expect("a window");
            TimeWindowSequence::new(vec![window]).to_array_within(&grid, dropna, limit)
        }
    }

    /// The limit counts appended values: a grid of exactly `limit` values passes, one more
    /// value is a `MemoryError` (4 steps of 1 µs, a limit of 3 and 4 in place of 2^32).
    #[test]
    fn the_grid_limit_counts_appended_values() {
        for dropna in [false, true] {
            let ones = micro_grid_values(dropna, 4, false).expect("4 values within 4");
            assert_eq!(ones, vec![1.0; 4]);
            let error = micro_grid_values(dropna, 3, false).expect_err("4 values beyond 3");
            assert_eq!(kind(&error), Some(Kind::MemoryError));
        }
        let nans = micro_grid_values(false, 4, true).expect("4 NaNs within 4");
        assert_eq!(nans.len(), 4);
        assert!(nans.iter().all(|v| v.is_nan()));
        let error = micro_grid_values(false, 3, true).expect_err("4 NaNs beyond 3");
        assert_eq!(kind(&error), Some(Kind::MemoryError));
    }

    /// With `dropna`, a step of a window without a value appends nothing and is not
    /// counted: 4 such steps pass a limit of 0.
    #[test]
    fn the_grid_limit_skips_steps_that_append_nothing() {
        let dropped = micro_grid_values(true, 0, true).expect("no values within 0");
        assert!(dropped.is_empty());
        let error = micro_grid_values(false, 0, true).expect_err("NaNs beyond 0");
        assert_eq!(kind(&error), Some(Kind::MemoryError));
    }

    /// Date-times whose public fields no Python `datetime` holds: month 13, month 0, day 0
    /// and day 32, and on a valid date hour 24 and fold 2 (the clock checked on its own).
    fn malformed() -> Vec<DateTime> {
        let valid = naive(0).n;
        let mut out: Vec<DateTime> = [(13, 1), (0, 1), (1, 0), (1, 32)]
            .into_iter()
            .map(|(month, day)| {
                let n = Naive {
                    month,
                    day,
                    ..valid
                };
                DateTime::new(n, 0, None, DtClass::Pendulum)
            })
            .collect();
        out.push(DateTime::new(
            Naive { hour: 24, ..valid },
            0,
            None,
            DtClass::Pendulum,
        ));
        out.push(DateTime::new(valid, 2, None, DtClass::Pendulum));
        out
    }

    fn not_implemented<T: std::fmt::Debug>(outcome: Result<T, Error>) {
        let error = outcome.expect_err("no Python value");
        assert_eq!(kind(&error), Some(Kind::NotImplementedError), "{error}");
    }

    /// Every function that reads a date-time refuses fields outside Python's domain with
    /// `NotImplementedError` instead of indexing the calendar by them.
    #[test]
    fn date_fields_outside_python_are_not_implemented() {
        let hour = Duration::timedelta(TimeDelta::from_microseconds(3_600_000_000).expect("1 h"));
        let midnight = Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time");
        let mut init = TimeWindowInit::new(midnight.clone());
        init.end_time = Some(midnight);
        init.day_of_week = Some(DayOfWeek::Int(6));
        let window = TimeWindow::new(init.clone(), &C_DAY_NAMES).expect("a window");
        let value_window = ValueTimeWindow::new(init, Some(1.0), &C_DAY_NAMES).expect("a window");
        let mut windows = TimeWindowSequence::new(vec![window.clone()]);
        let values = ValueTimeWindowSequence::new(vec![value_window.clone()]);
        let cycles = CycleTimeWindowSequence::new(vec![value_window]);
        let valid = naive(0);
        for dt in malformed() {
            not_implemented(window.matches_start_date(&dt));
            not_implemented(window.window_start_end(&dt));
            not_implemented(window.contains(&dt, None));
            not_implemented(window.earliest_start_time(&hour, Some(&dt)));
            not_implemented(window.latest_start_time(&hour, Some(&dt)));
            not_implemented(window.can_fit_duration(&hour, Some(&dt)));
            not_implemented(window.available_duration(Some(&dt)));
            not_implemented(windows.contains(&dt, None));
            not_implemented(windows.earliest_start_time(&hour, Some(&dt)));
            not_implemented(windows.latest_start_time(&hour, Some(&dt)));
            not_implemented(windows.can_fit_duration(&hour, Some(&dt)));
            not_implemented(windows.available_duration(Some(&dt)));
            not_implemented(windows.get_applicable_windows(Some(&dt)));
            not_implemented(windows.find_windows_for_duration(&hour, Some(&dt)));
            not_implemented(windows.get_all_possible_start_times(&hour, Some(&dt)));
            not_implemented(windows.sort_windows_by_start_time(Some(&dt)));
            for (start, end) in [(&dt, &valid), (&valid, &dt)] {
                not_implemented(windows.to_array(start, end, &hour, false, "context", true));
                not_implemented(values.to_array(start, end, &hour, false, "context", true));
                not_implemented(cycles.cycle_to_array(
                    Cycle::Int(1),
                    start,
                    end,
                    &hour,
                    false,
                    "context",
                    true,
                ));
                not_implemented(cycles.cycles_to_matrix(start, end, &hour));
            }
            not_implemented(values.get_value_for_datetime(&dt));
            let _ = TimeWindow::transform_to_duration(&Input::DateTime(dt.clone()));
        }
    }

    /// A window whose own time or date fields no Python value holds is refused the same
    /// way, at construction and in its methods.
    #[test]
    fn window_fields_outside_python_are_not_implemented() {
        let hour = Duration::timedelta(TimeDelta::from_microseconds(3_600_000_000).expect("1 h"));
        let late = Time {
            hour: 24,
            ..Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time")
        };
        let built = TimeWindow::new(TimeWindowInit::new(late.clone()), &C_DAY_NAMES);
        let error = built.expect_err("no Python time");
        assert!(
            matches!(&error.failure, Failure::Raised(e) if kind(e) == Some(Kind::NotImplementedError)),
            "{error:?}"
        );
        let date = Date {
            month: 13,
            ..Date::new(2024, 1, 1, DateClass::Pendulum).expect("a valid date")
        };
        let mut init =
            TimeWindowInit::new(Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a time"));
        init.date = Some(date);
        let built = TimeWindow::new(init.clone(), &C_DAY_NAMES);
        assert!(built.is_err());
        init.date = None;
        let mut end_init = init.clone();
        end_init.end_time = Some(late.clone());
        let error = TimeWindow::new(end_init, &C_DAY_NAMES).expect_err("no Python end time");
        assert_eq!(error.loc, Some("end_time"));
        assert!(
            matches!(&error.failure, Failure::Raised(e) if kind(e) == Some(Kind::NotImplementedError)),
            "{error:?}"
        );
        let valid = TimeWindow::new(init, &C_DAY_NAMES).expect("a window");
        let end_window = TimeWindow {
            end_time: Some(late.clone()),
            ..valid.clone()
        };
        let late_window = TimeWindow {
            start_time: late,
            ..valid.clone()
        };
        let date_window = TimeWindow {
            date: Some(date),
            ..valid
        };
        for window in [late_window, date_window, end_window] {
            not_implemented(window.contains(&naive(0), None));
            not_implemented(window.matches_start_date(&naive(0)));
            not_implemented(window.window_start_end(&naive(0)));
            not_implemented(window.earliest_start_time(&hour, Some(&naive(0))));
            not_implemented(TimeWindowSequence::new(vec![window]).to_array(
                &naive(0),
                &naive(1),
                &hour,
                false,
                "context",
                true,
            ));
        }
    }

    /// The production bound of a grid is 2^32 values (2^35 bytes of floats), stated as a
    /// number: no grid of that size is built.
    #[test]
    fn the_production_grid_limit_is_2_pow_32_values() {
        assert_eq!(MAX_GRID_VALUES, 1_u64 << 32);
        assert_eq!(MAX_GRID_VALUES * 8, eos_numeric::MEMORY_BOUND);
    }

    fn berlin(hour: i64) -> DateTime {
        let n = Naive::new(2024, 1, 1, hour, 0, 0, 0).expect("a valid date-time");
        let zone = eos_time::tz::timezone("Europe/Berlin").expect("a zone");
        DateTime::new(n, 0, Some(zone), DtClass::Pendulum)
    }

    /// Intervals of one hour in Europe/Berlin whose start or end point no Python value
    /// holds (a date-time of month 13, a date of month 13).
    fn malformed_intervals() -> Vec<Duration> {
        let interval = berlin(1).minus_datetime(&berlin(0)).expect("an interval");
        assert!(interval.total_seconds() != 0.0);
        let mut out = Vec::new();
        for at_start in [true, false] {
            let mut d = interval.clone();
            let data = d.interval.as_mut().expect("an interval");
            let end = if at_start {
                &mut data.start
            } else {
                &mut data.end
            };
            if let IntervalEnd::DateTime(dt) = end {
                dt.n.month = 13;
            }
            out.push(d);
        }
        let mut d = interval.clone();
        let date = Date {
            month: 13,
            ..Date::new(2024, 1, 1, DateClass::Pendulum).expect("a valid date")
        };
        d.interval.as_mut().expect("an interval").start = IntervalEnd::Date(date);
        out.push(d);
        out
    }

    fn whole_day() -> TimeWindowInit {
        let midnight = Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time");
        let mut init = TimeWindowInit::new(midnight.clone());
        init.end_time = Some(midnight);
        init
    }

    fn init_not_implemented(
        built: std::result::Result<TimeWindow, super::InitError>,
        loc: &'static str,
    ) {
        let error = built.expect_err("no Python value");
        assert_eq!(error.loc, Some(loc));
        assert!(
            matches!(&error.failure, Failure::Raised(e) if kind(e) == Some(Kind::NotImplementedError)),
            "{error:?}"
        );
    }

    /// An `Interval` with such an end point is refused wherever a duration is read:
    /// `serialize_duration` formatted the end point and indexed the zone data by month 13.
    #[test]
    fn interval_end_points_outside_python_are_not_implemented() {
        let window = TimeWindow::new(whole_day(), &C_DAY_NAMES).expect("a window");
        let value_window =
            ValueTimeWindow::new(whole_day(), Some(1.0), &C_DAY_NAMES).expect("a window");
        let windows = TimeWindowSequence::new(vec![window.clone()]);
        let values = ValueTimeWindowSequence::new(vec![value_window.clone()]);
        let cycles = CycleTimeWindowSequence::new(vec![value_window]);
        let (start, end) = (berlin(0), berlin(3));
        for d in malformed_intervals() {
            not_implemented(TimeWindow::serialize_duration(&d));
            not_implemented(super::pydantic_duration(&d));
            not_implemented(TimeWindow::transform_to_duration(&Input::Duration(
                d.clone(),
            )));
            not_implemented(TimeWindow::transform_to_duration(&Input::List(vec![
                Input::Duration(d.clone()),
            ])));
            not_implemented(window.contains(&start, Some(&d)));
            not_implemented(window.earliest_start_time(&d, Some(&start)));
            not_implemented(window.latest_start_time(&d, Some(&start)));
            not_implemented(window.can_fit_duration(&d, Some(&start)));
            not_implemented(windows.find_windows_for_duration(&d, Some(&start)));
            not_implemented(windows.to_array(&start, &end, &d, false, "context", true));
            not_implemented(values.to_array(&start, &end, &d, false, "context", true));
            not_implemented(cycles.cycle_to_array(
                Cycle::Int(1),
                &start,
                &end,
                &d,
                false,
                "context",
                true,
            ));
            not_implemented(cycles.cycles_to_matrix(&start, &end, &d));
            let literal = TimeWindow {
                duration: d.clone(),
                ..window.clone()
            };
            not_implemented(literal.contains(&start, None));
            not_implemented(literal.window_start_end(&start));
            let mut init = whole_day();
            init.duration = Some(Input::Duration(d));
            init_not_implemented(TimeWindow::new(init, &C_DAY_NAMES), "duration");
        }
    }

    /// A `datetime.timezone` offset of 24 hours, which Python refuses to build, on a
    /// date-time or on a time.
    #[test]
    fn zones_outside_python_are_not_implemented() {
        let day = TimeDelta::from_microseconds(86_400_000_000).expect("a day");
        let zone = eos_time::tz::std_timezone(day, None);
        let window = TimeWindow::new(whole_day(), &C_DAY_NAMES).expect("a window");
        for class in [DtClass::Pendulum, DtClass::Stdlib] {
            let dt = DateTime::new(naive(0).n, 0, Some(zone.clone()), class);
            not_implemented(window.contains(&dt, None));
            not_implemented(TimeWindowSequence::new(vec![window.clone()]).to_array(
                &dt,
                &dt,
                &Duration::timedelta(TimeDelta::from_microseconds(1).expect("1 µs")),
                false,
                "context",
                true,
            ));
        }
        let time = Time {
            tz: Some(zone),
            ..Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time")
        };
        init_not_implemented(
            TimeWindow::new(TimeWindowInit::new(time.clone()), &C_DAY_NAMES),
            "start_time",
        );
        let literal = TimeWindow {
            start_time: time,
            ..window
        };
        not_implemented(literal.contains(&naive(0), None));
    }

    /// A sequence checks every window and its arguments first, also where it would read
    /// no window: an empty grid, an empty sequence.
    #[test]
    fn sequences_check_every_window_and_argument() {
        let window = TimeWindow::new(whole_day(), &C_DAY_NAMES).expect("a window");
        let late = Time {
            hour: 24,
            ..Time::new(0, 0, 0, 0, None, TimeClass::Eos).expect("a valid time")
        };
        let bad = TimeWindow {
            end_time: Some(late),
            ..window.clone()
        };
        let hour = Duration::timedelta(TimeDelta::from_microseconds(3_600_000_000).expect("1 h"));
        let mut both = TimeWindowSequence::new(vec![window.clone(), bad.clone()]);
        // An empty grid reads no window.
        not_implemented(both.to_array(&naive(0), &naive(0), &hour, false, "context", true));
        not_implemented(both.contains(&naive(0), None));
        not_implemented(both.sort_windows_by_start_time(Some(&naive(0))));
        let values = ValueTimeWindowSequence::new(vec![ValueTimeWindow {
            window: bad,
            value: Some(1.0),
        }]);
        not_implemented(values.get_value_for_datetime(&naive(0)));
        not_implemented(values.to_array(&naive(0), &naive(0), &hour, false, "context", true));
        let cycles = CycleTimeWindowSequence::new(values.sequence.windows.clone());
        not_implemented(cycles.num_cycles());
        let empty: TimeWindowSequence = TimeWindowSequence::new(Vec::new());
        for dt in malformed() {
            not_implemented(empty.contains(&dt, None));
            not_implemented(empty.earliest_start_time(&hour, Some(&dt)));
            not_implemented(empty.available_duration(Some(&dt)));
            not_implemented(empty.get_applicable_windows(Some(&dt)));
        }
    }

    /// `int()` of the cycles follows Python's order of ints, also beyond 64 bits.
    #[test]
    fn cycles_beyond_64_bits_order_like_ints() {
        let big = Cycle::of(1e19).expect("an int");
        let small = Cycle::of(-1e19).expect("an int");
        assert_eq!(big, Cycle::Big(1e19));
        assert_eq!(Cycle::of(2.9).expect("an int"), Cycle::Int(2));
        assert!(big.order(Cycle::Int(i64::MAX)).is_gt());
        assert!(small.order(Cycle::Int(i64::MIN)).is_lt());
        assert!(small.order(big).is_lt());
    }
}
