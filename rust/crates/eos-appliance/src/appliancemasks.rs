//! Which orders a run may have served, without evaluating every minute: port of
//! `akkudoktoreos/devices/appliancemasks.py`.
//!
//! Gives exactly the masks of the direct evaluation. The openings of a window depend on the
//! local day only. Between two thresholds (a window opens or closes, or does so one run
//! earlier, or a local day begins) the answer does not change, so one sample per stretch is
//! enough.
//!
//! A moment is a Python int of microseconds (`_us`), here an [`Int`]: the moments of
//! date-times fit 64 bits, but a run, a count of samples and the moments computed from
//! them are ints without a limit (a run of 10^300 seconds is a valid setting). A mask is a
//! set of the cycles of a day as a Python int ([`Mask`]), of any number of cycles.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use eos_numeric::pyfmt::float_repr;
use eos_time::datetime::{Date, DateTime, DtClass, Units};
use eos_time::datetimeutil::{Formatted, Input, start_of_day, to_duration};
use eos_time::duration::Duration;
use eos_time::error::{Kind, PyError};
use eos_time::timedelta::Num;
use eos_timewindow::configabc::{AsWindow, DayOfWeek, TimeWindow};

use crate::Result;
use crate::pynum::{Int, Mask, reserve};

/// `SECOND`: microseconds of a second.
pub const SECOND: i64 = 1_000_000;
/// `MINUTE`: microseconds of a minute.
pub const MINUTE: i64 = 60 * SECOND;

/// The openings of the windows from one start of a window to its exclusive end, in
/// microseconds.
pub type Openings = Vec<(Int, Int)>;

/// The openings that count for runs starting on one local day: those of the shared windows
/// (`None` without them) and those of each cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayOpenings {
    /// The openings of the windows of all cycles, `None` without a restriction.
    pub shared: Option<Openings>,
    /// The openings of the windows of each cycle.
    pub cycles: Vec<Openings>,
}

/// The `AttributeError` of a pendulum method that `datetime.datetime` does not have.
fn no_attribute(name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!("'datetime.datetime' object has no attribute '{name}'"),
    )
}

/// `moment.add(**units)` or `moment.subtract(**units)`.
pub(crate) fn shift(
    moment: &DateTime,
    units: &Units,
    forward: bool,
) -> std::result::Result<DateTime, PyError> {
    if moment.class == DtClass::Stdlib {
        return Err(no_attribute(if forward { "add" } else { "subtract" }));
    }
    if forward {
        moment.add(units)
    } else {
        moment.subtract(units)
    }
}

/// An int of Python as the argument of `add(minutes=...)` or `subtract(days=...)`: beyond
/// 64 bits `timedelta` refuses it.
fn c_long(value: &Int) -> std::result::Result<i64, PyError> {
    value
        .to_i64()
        .ok_or_else(|| PyError::overflow("Python int too large to convert to C int"))
}

/// [`check_moment`] as an error of this module.
fn checked_moment(moment: &DateTime) -> Result<()> {
    Ok(check_moment(moment)?)
}

/// The `PyError` of a check of `eos_timewindow` (always one).
fn checked(result: crate::Result<()>) -> std::result::Result<(), PyError> {
    result.map_err(|error| match error {
        eos_timewindow::Error::Py(error) => error,
        other => PyError::new(Kind::NotImplementedError, other.to_string()),
    })
}

/// The fields of `moment` are those of a Python date-time
/// ([`eos_timewindow::configabc::check_datetime`]): the public fields of `eos_time` can
/// hold others, which its calendar indexes by.
///
/// # Errors
///
/// `NotImplementedError("no Python datetime has these fields: ...")`.
pub fn check_moment(moment: &DateTime) -> std::result::Result<(), PyError> {
    checked(eos_timewindow::configabc::check_datetime(moment))
}

/// The fields of `date` are those of a Python date
/// ([`eos_timewindow::configabc::check_date`]).
///
/// # Errors
///
/// `NotImplementedError("no Python date has these fields: ...")`.
pub fn check_day(date: &Date) -> std::result::Result<(), PyError> {
    checked(eos_timewindow::configabc::check_date(date))
}

/// The fields of `duration` are those of a Python value
/// ([`eos_timewindow::configabc::check_duration`]).
///
/// # Errors
///
/// `NotImplementedError` for an end of its interval that no Python value has.
pub fn check_span(duration: &Duration) -> std::result::Result<(), PyError> {
    checked(eos_timewindow::configabc::check_duration(duration))
}

/// `_us(moment)`: the moment in whole microseconds, `round(moment.timestamp() * SECOND)`.
///
/// # Errors
///
/// The errors of `timestamp()`; [`check_moment`].
pub fn us(moment: &DateTime) -> std::result::Result<Int, PyError> {
    check_moment(moment)?;
    Int::round_f64(moment.timestamp()? * 1e6)
}

/// `_allows(intervals, start, run, merge)`: whether the openings cover the run, with the
/// rules of `_windows_allow_run`.
///
/// One opening must cover the run; with `merge` several openings that meet or overlap
/// may too.
#[must_use]
pub fn allows(intervals: &[(Int, Int)], start: &Int, run: &Int, merge: bool) -> bool {
    let end = start.add(run);
    if intervals
        .iter()
        .any(|(opening, closing)| opening <= start && &end <= closing)
    {
        return true;
    }
    if !merge {
        return false;
    }
    let mut covered = start.clone();
    let mut touching: Vec<&(Int, Int)> = intervals
        .iter()
        .filter(|(opening, closing)| opening < &end && closing > start)
        .collect();
    touching.sort_unstable();
    for (opening, closing) in touching {
        if opening > &covered {
            return false;
        }
        if closing > &covered {
            covered = closing.clone();
        }
        if covered >= end {
            return true;
        }
    }
    false
}

/// Whether the date, weekday and month of the window let it open on the day of `anchor`
/// (the checks of `_openings`).
pub(crate) fn opens_on(window: &TimeWindow, anchor: &DateTime) -> bool {
    if let Some(date) = &window.date {
        let a = anchor.date();
        if (a.year, a.month, a.day) != (date.year, date.month, date.day) {
            return false;
        }
    }
    match &window.day_of_week {
        None => {}
        // `WeekDay` is an `IntEnum`: it equals an int, never a str.
        Some(DayOfWeek::Int(day)) if *day == i64::from(anchor.day_of_week()) => {}
        Some(_) => return false,
    }
    if let Some(month) = window.month
        && month != i64::from(anchor.n.month)
    {
        return false;
    }
    true
}

/// `OrderMasks`: the masks of the orders (bit per cycle) that runs of one appliance may
/// have served.
///
/// The openings of each local day are kept from one call to the next, by the moment of its
/// midnight (`_days`): a day evaluated in one zone is used for any later date-time whose
/// day begins at the same moment, as in the reference. The fields are read-only: the
/// kept openings belong to the windows the masks were made with.
#[derive(Clone, Debug)]
pub struct OrderMasks {
    shared: Option<Vec<TimeWindow>>,
    cycles: Vec<Vec<TimeWindow>>,
    run: Int,
    duration: Duration,
    samples: Int,
    days: BTreeMap<Int, Rc<DayOpenings>>,
}

impl OrderMasks {
    /// `OrderMasks(shared, cycles, run_seconds)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a NaN and `OverflowError` for an infinite `run_seconds` (`round`);
    /// the errors of `to_duration`.
    pub fn new<S: AsWindow, C: AsWindow>(
        shared: Option<&[S]>,
        cycles: &[Vec<C>],
        run_seconds: f64,
    ) -> Result<Self> {
        let run = Int::round_f64(run_seconds * 1e6)?;
        let text = format!("{} seconds", float_repr(run_seconds));
        let duration = match to_duration(&Input::Str(text), &Input::None)? {
            Formatted::Value(duration) => duration,
            Formatted::Text(_) => {
                return Err(PyError::new(
                    Kind::NotImplementedError,
                    "to_duration returned a string without as_string",
                )
                .into());
            }
        };
        let samples = Int::ceil_f64(run_seconds / 60.0)?;
        Ok(Self {
            shared: shared.map(|windows| windows.iter().map(|w| w.window().clone()).collect()),
            cycles: cycles
                .iter()
                .map(|windows| windows.iter().map(|w| w.window().clone()).collect())
                .collect(),
            run,
            duration,
            samples,
            days: BTreeMap::new(),
        })
    }

    /// `shared`: the windows of all cycles, `None` without a restriction.
    #[must_use]
    pub fn shared(&self) -> Option<&[TimeWindow]> {
        self.shared.as_deref()
    }

    /// `cycles`: the windows of each cycle, empty without a restriction.
    #[must_use]
    pub fn cycles(&self) -> &[Vec<TimeWindow>] {
        &self.cycles
    }

    /// `run`: the duration of a run [microseconds].
    #[must_use]
    pub fn run(&self) -> &Int {
        &self.run
    }

    /// `duration`: `to_duration(f"{run_seconds} seconds")`.
    #[must_use]
    pub fn duration(&self) -> &Duration {
        &self.duration
    }

    /// `samples`: `math.ceil(run_seconds / 60)`.
    #[must_use]
    pub fn samples(&self) -> &Int {
        &self.samples
    }

    /// The moments of the midnights whose openings are kept, in order (`sorted(_days)`).
    pub fn midnights(&self) -> impl Iterator<Item = &Int> + '_ {
        self.days.keys()
    }

    /// `_openings(windows, day)`: the openings of the windows that count for a run starting
    /// on the local day of `day`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a `datetime.datetime`; the errors of the date-time arithmetic.
    pub fn openings(windows: &[TimeWindow], day: &DateTime) -> Result<Openings> {
        checked_moment(day)?;
        let mut result = Vec::new();
        let one = Int::from(1_i64);
        for window in windows {
            let days_back = Int::ceil_f64(window.duration.total_seconds() / 86400.0)?.add(&one);
            let mut offset = Int::zero();
            while offset < days_back.add(&one) {
                let anchor = shift(
                    day,
                    &Units {
                        days: Num::Int(c_long(&offset)?),
                        ..Units::default()
                    },
                    false,
                )?;
                offset = offset.add(&one);
                if !opens_on(window, &anchor) {
                    continue;
                }
                let (opening, closing) = window.window_start_end(&anchor)?;
                result.push((us(&opening)?, us(&closing)?));
            }
        }
        Ok(result)
    }

    /// `_day(midnight, day)`: the openings of the day that begins at `midnight`, computed
    /// with `day` the first time.
    fn day(&mut self, midnight: &Int, day: &DateTime) -> Result<Rc<DayOpenings>> {
        if let Some(found) = self.days.get(midnight) {
            return Ok(Rc::clone(found));
        }
        let shared = match &self.shared {
            None => None,
            Some(windows) => Some(Self::openings(windows, day)?),
        };
        let mut cycles = Vec::new();
        reserve(&mut cycles, self.cycles.len(), "the openings of each cycle")?;
        for windows in &self.cycles {
            cycles.push(Self::openings(windows, day)?);
        }
        let openings = Rc::new(DayOpenings { shared, cycles });
        self.days.insert(midnight.clone(), Rc::clone(&openings));
        Ok(openings)
    }

    /// `_mask(openings, start, run)`: the cycles whose windows let the run start.
    fn mask(&self, openings: &DayOpenings, start: &Int, run: &Int) -> Result<Mask> {
        if let Some(shared) = &openings.shared
            && !allows(shared, start, run, false)
        {
            return Ok(Mask::zero());
        }
        let mut mask = Mask::zero();
        for (cycle, (intervals, windows)) in (0_u64..).zip(openings.cycles.iter().zip(&self.cycles))
        {
            if windows.is_empty() || allows(intervals, start, run, true) {
                mask.set(cycle)?;
            }
        }
        Ok(mask)
    }

    /// `_stretches(first, step, count, run)`: the first index and the mask of each stretch
    /// of samples with one mask.
    ///
    /// The samples are `first + i * step` for `i` below `count` [microseconds]; the mask is
    /// evaluated for a run of `run` microseconds. Index 0 is always a stretch, also with a
    /// `count` of 0 or less.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a `datetime.datetime`; `ZeroDivisionError` for a step of 0 when
    /// there is a threshold; the errors of the date-time arithmetic.
    pub fn stretches(
        &mut self,
        first: &DateTime,
        step: &Int,
        count: &Int,
        run: &Int,
    ) -> Result<(Vec<Int>, Vec<Mask>)> {
        let origin = us(first)?;
        let one = Int::from(1_i64);
        let last = origin.add(&count.sub(&one).mul(step));
        let mut day = start_of_day(first)?;
        let mut midnights: Vec<Int> = Vec::new();
        let mut days: Vec<Rc<DayOpenings>> = Vec::new();
        while midnights.is_empty() || us(&day)? <= last {
            let midnight = us(&day)?;
            days.push(self.day(&midnight, &day)?);
            midnights.push(midnight);
            let next = shift(
                &day,
                &Units {
                    days: Num::Int(1),
                    ..Units::default()
                },
                true,
            )?;
            day = start_of_day(&next)?;
        }
        let mut thresholds: BTreeSet<Int> = midnights.iter().skip(1).cloned().collect();
        for openings in &days {
            for intervals in openings.shared.iter().chain(openings.cycles.iter()) {
                for (opening, closing) in intervals {
                    for moment in [opening, closing] {
                        thresholds.insert(moment.clone());
                        thresholds.insert(moment.sub(run));
                    }
                }
            }
        }
        let mut indexes = BTreeSet::from([Int::zero()]);
        for threshold in thresholds {
            let index = threshold.sub(&origin).floor_div(step)?;
            let next = index.add(&one);
            for i in [index, next] {
                if !i.is_negative() && &i < count {
                    indexes.insert(i);
                }
            }
        }
        let starts: Vec<Int> = indexes.into_iter().collect();
        let mut masks = Vec::new();
        reserve(&mut masks, starts.len(), "the masks of the starts")?;
        for index in &starts {
            let moment = origin.add(&index.mul(step));
            // `days[bisect_right(midnights, moment) - 1]`: before the first midnight the
            // index -1 is the last day.
            let position = midnights.partition_point(|m| m <= &moment);
            let openings = match position.checked_sub(1) {
                Some(i) => &days[i],
                None => &days[days.len() - 1],
            };
            masks.push(self.mask(openings, &moment, run)?);
        }
        Ok((starts, masks))
    }

    /// `of_run(start)`: the masks of a run by its whole run, its start, or any part of it.
    ///
    /// # Errors
    ///
    /// The errors of [`OrderMasks::stretches`] and of [`OrderMasks::whole`].
    pub fn of_run(&mut self, start: &DateTime) -> Result<BTreeSet<Mask>> {
        let samples = self.samples.clone();
        let masks = self
            .stretches(start, &Int::from(MINUTE), &samples, &Int::from(SECOND))?
            .1;
        let touched = masks
            .iter()
            .fold(Mask::zero(), |touched, mask| touched.or(mask));
        let whole = self.whole(start)?;
        // Index 0 is always a stretch: `masks[0]` exists.
        let begin = masks.into_iter().next().unwrap_or_default();
        Ok(BTreeSet::from([whole, begin, touched]))
    }

    /// `_whole(start)`: the mask of the whole run, which ends as in `_windows_allow_run`
    /// (`start + duration` with pendulum's addition of a `Duration`).
    ///
    /// # Errors
    ///
    /// The errors of the date-time arithmetic.
    pub fn whole(&mut self, start: &DateTime) -> Result<Mask> {
        checked_moment(start)?;
        let end = if start.class == DtClass::Stdlib {
            start.add_td(&self.duration.td)?
        } else {
            start.plus_duration(&self.duration)?
        };
        let seconds = end.minus_datetime(start)?.total_seconds();
        let day = start_of_day(start)?;
        let openings = self.day(&us(&day)?, &day)?;
        let begin = us(start)?;
        let run = Int::round_f64(seconds * 1e6)?;
        self.mask(&openings, &begin, &run)
    }

    /// `of_samples(midnight, now, step)`: the masks of the runs that started at `midnight`
    /// and every `step` minutes up to `now`, each counted as in [`OrderMasks::of_run`].
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError` for a step of 0; the errors of [`OrderMasks::stretches`] and of
    /// [`OrderMasks::whole`].
    pub fn of_samples(
        &mut self,
        midnight: &DateTime,
        now: &DateTime,
        step: &Int,
    ) -> Result<BTreeSet<Mask>> {
        let one = Int::from(1_i64);
        let span = us(now)?.sub(&us(midnight)?);
        let count = span.floor_div(&step.mul(&Int::from(MINUTE)))?.add(&one);
        if count <= Int::zero() {
            return Ok(BTreeSet::new());
        }
        let total = count.sub(&one).mul(step).add(&self.samples);
        let (starts, points) =
            self.stretches(midnight, &Int::from(MINUTE), &total, &Int::from(SECOND))?;
        let mut masks = BTreeSet::new();
        // `range(0, count * step, step)`: `count` values of either sign of `step`.
        let mut k = Int::zero();
        while k < count {
            let minute = k.mul(step);
            k = k.add(&one);
            let first = starts.partition_point(|s| s <= &minute);
            let end = minute.add(&self.samples);
            let last = starts.partition_point(|s| s < &end);
            // `first - 1` is -1 before the first start: `points[-1]` and the slice
            // `points[-1:last]` (from the last point).
            let first = first.checked_sub(1).unwrap_or(points.len() - 1);
            let touched = points
                .get(first..last)
                .unwrap_or(&[])
                .iter()
                .fold(Mask::zero(), |touched, mask| touched.or(mask));
            let start = shift(
                midnight,
                &Units {
                    minutes: Num::Int(c_long(&minute)?),
                    ..Units::default()
                },
                true,
            )?;
            masks.insert(self.whole(&start)?);
            masks.insert(points[first].clone());
            masks.insert(touched);
        }
        Ok(masks)
    }

    /// `of_past(midnight, now)`: the masks of every run that started since `midnight` and
    /// before `now`, by its whole run and by its start.
    ///
    /// # Errors
    ///
    /// The errors of [`OrderMasks::stretches`].
    pub fn of_past(&mut self, midnight: &DateTime, now: &DateTime) -> Result<BTreeSet<Mask>> {
        let count = us(now)?.sub(&us(midnight)?);
        if count <= Int::zero() {
            return Ok(BTreeSet::new());
        }
        let run = self.run.clone();
        let one = Int::from(1_i64);
        let mut masks: BTreeSet<Mask> = self
            .stretches(midnight, &one, &count, &run)?
            .1
            .into_iter()
            .collect();
        masks.extend(
            self.stretches(midnight, &one, &count, &Int::from(SECOND))?
                .1,
        );
        Ok(masks)
    }
}

#[cfg(test)]
mod tests {
    use eos_time::datetime::{DateTime, DtClass, Naive};
    use eos_time::error::Kind;
    use eos_time::tz;

    use super::*;

    /// 2024-01-01 00:00 UTC with month 13: the public fields hold it, no Python value does.
    fn month_13() -> DateTime {
        let mut n = Naive::new(2024, 1, 1, 0, 0, 0, 0).expect("a date-time");
        n.month = 13;
        DateTime::new(n, 0, Some(tz::utc()), DtClass::Pendulum)
    }

    #[test]
    fn fields_no_python_value_has_are_refused() {
        let error = us(&month_13()).unwrap_err();
        assert_eq!(error.kind, Kind::NotImplementedError);
        let mut masks =
            OrderMasks::new::<TimeWindow, TimeWindow>(None, &[], 3600.0).expect("masks");
        for result in [
            masks.of_run(&month_13()).map(|_| ()),
            masks.whole(&month_13()).map(|_| ()),
            masks.of_past(&month_13(), &month_13()).map(|_| ()),
            OrderMasks::openings(&[], &month_13()).map(|_| ()),
        ] {
            assert!(result.is_err());
        }
    }
}
