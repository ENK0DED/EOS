//! Which orders a run may have served, without evaluating every minute: port of
//! `akkudoktoreos/devices/appliancemasks.py`.
//!
//! Gives exactly the masks of the direct evaluation. The openings of a window depend on the
//! local day only. Between two thresholds (a window opens or closes, or does so one run
//! earlier, or a local day begins) the answer does not change, so one sample per stretch is
//! enough.
//!
//! A moment is an int of microseconds (`_us`), here an `i128`: the moments of date-times fit
//! 64 bits, a run of `timedelta`'s range does not. A mask is a bit set of the cycles of a day
//! (`u64`); Python's masks are ints without a limit, so more than 63 cycles are refused with
//! a `NotImplementedError`.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use eos_numeric::pyfmt::float_repr;
use eos_time::datetime::{DateTime, DtClass, Units};
use eos_time::datetimeutil::{Formatted, Input, start_of_day, to_duration};
use eos_time::duration::Duration;
use eos_time::error::{Kind, PyError};
use eos_time::pyint::floor_div_128;
use eos_time::timedelta::Num;
use eos_timewindow::configabc::{AsWindow, DayOfWeek, TimeWindow};

use crate::Result;

/// `SECOND`: microseconds of a second.
pub const SECOND: i128 = 1_000_000;
/// `MINUTE`: microseconds of a minute.
pub const MINUTE: i128 = 60 * SECOND;
/// The most cycles whose masks the port holds (a mask is a `u64` below `2**63`).
pub const MAX_CYCLES: usize = 63;

/// The openings of the windows from one start of a window to its exclusive end, in
/// microseconds.
pub type Openings = Vec<(i128, i128)>;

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

/// An int of Python as the argument of `add(minutes=...)`: beyond 64 bits `timedelta`
/// refuses it.
fn c_long(value: i128) -> std::result::Result<i64, PyError> {
    i64::try_from(value).map_err(|_| PyError::overflow("Python int too large to convert to C int"))
}

/// `round(x)` of a float as an int, `None` beyond the range of `i128`.
///
/// # Errors
///
/// `ValueError` for NaN and `OverflowError` for an infinity, as `round` raises them.
pub(crate) fn round_int(x: f64) -> std::result::Result<Option<i128>, PyError> {
    float_int(x, x.round_ties_even())
}

/// `math.ceil(x)` as an int, `None` beyond the range of `i128`.
pub(crate) fn ceil_int(x: f64) -> std::result::Result<Option<i128>, PyError> {
    float_int(x, x.ceil())
}

fn float_int(x: f64, whole: f64) -> std::result::Result<Option<i128>, PyError> {
    if x.is_nan() {
        return Err(PyError::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(PyError::overflow(
            "cannot convert float infinity to integer",
        ));
    }
    // 2**127 is exact as a float; every float below it in magnitude is an exact i128.
    const LIMIT: f64 = 170_141_183_460_469_231_731_687_303_715_884_105_728.0;
    if whole.abs() >= LIMIT {
        return Ok(None);
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(Some(whole as i128))
}

/// `_us(moment)`: the moment in whole microseconds, `round(moment.timestamp() * SECOND)`.
///
/// # Errors
///
/// The errors of `timestamp()`.
pub fn us(moment: &DateTime) -> std::result::Result<i128, PyError> {
    let product = moment.timestamp()? * 1e6;
    round_int(product)?.ok_or_else(|| {
        PyError::new(
            Kind::NotImplementedError,
            "a timestamp beyond 2**127 microseconds is not ported",
        )
    })
}

/// `_allows(intervals, start, run, merge)`: whether the openings cover the run, with the
/// rules of `_windows_allow_run`.
///
/// One opening must cover the run; with `merge` several openings that meet or overlap
/// may too.
#[must_use]
pub fn allows(intervals: &[(i128, i128)], start: i128, run: i128, merge: bool) -> bool {
    let end = start + run;
    if intervals
        .iter()
        .any(|&(opening, closing)| opening <= start && end <= closing)
    {
        return true;
    }
    if !merge {
        return false;
    }
    let mut covered = start;
    let mut touching: Vec<(i128, i128)> = intervals
        .iter()
        .copied()
        .filter(|&(opening, closing)| opening < end && closing > start)
        .collect();
    touching.sort_unstable();
    for (opening, closing) in touching {
        if opening > covered {
            return false;
        }
        covered = covered.max(closing);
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
/// day begins at the same moment, as in the reference.
#[derive(Clone, Debug)]
pub struct OrderMasks {
    /// `shared`: the windows of all cycles, `None` without a restriction.
    pub shared: Option<Vec<TimeWindow>>,
    /// `cycles`: the windows of each cycle, empty without a restriction.
    pub cycles: Vec<Vec<TimeWindow>>,
    /// `run`: the duration of a run [microseconds].
    pub run: i128,
    /// `duration`: `to_duration(f"{run_seconds} seconds")`.
    pub duration: Duration,
    /// `samples`: `math.ceil(run_seconds / 60)`.
    pub samples: i128,
    days: BTreeMap<i128, Rc<DayOpenings>>,
}

impl OrderMasks {
    /// `OrderMasks(shared, cycles, run_seconds)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a NaN and `OverflowError` for an infinite `run_seconds` (`round`);
    /// the errors of `to_duration`; `NotImplementedError` for more than [`MAX_CYCLES`]
    /// cycles.
    pub fn new<S: AsWindow, C: AsWindow>(
        shared: Option<&[S]>,
        cycles: &[Vec<C>],
        run_seconds: f64,
    ) -> Result<Self> {
        let run = round_int(run_seconds * 1e6)?;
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
        let too_long = || {
            PyError::new(
                Kind::NotImplementedError,
                "a run beyond 2**127 microseconds that to_duration accepts is not ported",
            )
        };
        let run = run.ok_or_else(too_long)?;
        let samples = ceil_int(run_seconds / 60.0)?.ok_or_else(too_long)?;
        if cycles.len() > MAX_CYCLES {
            return Err(PyError::new(
                Kind::NotImplementedError,
                format!(
                    "masks of {} cycles are not ported (at most {MAX_CYCLES})",
                    cycles.len()
                ),
            )
            .into());
        }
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

    /// The moments of the midnights whose openings are kept, in order (`sorted(_days)`).
    pub fn midnights(&self) -> impl Iterator<Item = i128> + '_ {
        self.days.keys().copied()
    }

    /// `_openings(windows, day)`: the openings of the windows that count for a run starting
    /// on the local day of `day`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a `datetime.datetime`; the errors of the date-time arithmetic.
    pub fn openings(windows: &[TimeWindow], day: &DateTime) -> Result<Openings> {
        let mut result = Vec::new();
        for window in windows {
            let days_back = ceil_int(window.duration.total_seconds() / 86400.0)?
                .ok_or_else(|| PyError::new(Kind::NotImplementedError, "duration out of range"))?
                + 1;
            let mut offset: i128 = 0;
            while offset < days_back + 1 {
                let anchor = shift(
                    day,
                    &Units {
                        days: Num::Int(c_long(offset)?),
                        ..Units::default()
                    },
                    false,
                )?;
                offset += 1;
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
    fn day(&mut self, midnight: i128, day: &DateTime) -> Result<Rc<DayOpenings>> {
        if let Some(found) = self.days.get(&midnight) {
            return Ok(Rc::clone(found));
        }
        let shared = match &self.shared {
            None => None,
            Some(windows) => Some(Self::openings(windows, day)?),
        };
        let mut cycles = Vec::with_capacity(self.cycles.len());
        for windows in &self.cycles {
            cycles.push(Self::openings(windows, day)?);
        }
        let openings = Rc::new(DayOpenings { shared, cycles });
        self.days.insert(midnight, Rc::clone(&openings));
        Ok(openings)
    }

    /// `_mask(openings, start, run)`: the cycles whose windows let the run start.
    fn mask(&self, openings: &DayOpenings, start: i128, run: i128) -> u64 {
        if let Some(shared) = &openings.shared
            && !allows(shared, start, run, false)
        {
            return 0;
        }
        let mut mask = 0;
        for (cycle, intervals) in openings.cycles.iter().enumerate() {
            let free = self.cycles.get(cycle).is_none_or(Vec::is_empty);
            if free || allows(intervals, start, run, true) {
                mask |= 1 << cycle;
            }
        }
        mask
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
        step: i128,
        count: i128,
        run: i128,
    ) -> Result<(Vec<i128>, Vec<u64>)> {
        let origin = us(first)?;
        let last = origin + (count - 1) * step;
        let mut day = start_of_day(first)?;
        let mut midnights: Vec<i128> = Vec::new();
        let mut days: Vec<Rc<DayOpenings>> = Vec::new();
        while midnights.is_empty() || us(&day)? <= last {
            let midnight = us(&day)?;
            midnights.push(midnight);
            days.push(self.day(midnight, &day)?);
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
        let mut thresholds: BTreeSet<i128> = midnights.iter().skip(1).copied().collect();
        for openings in &days {
            for intervals in openings.shared.iter().chain(openings.cycles.iter()) {
                for &(opening, closing) in intervals {
                    for moment in [opening, closing] {
                        thresholds.insert(moment);
                        thresholds.insert(moment - run);
                    }
                }
            }
        }
        let mut indexes = BTreeSet::from([0]);
        for threshold in thresholds {
            if step == 0 {
                return Err(PyError::new(
                    Kind::ZeroDivisionError,
                    "integer division or modulo by zero",
                )
                .into());
            }
            let index = floor_div_128(threshold - origin, step);
            for i in [index, index + 1] {
                if 0 <= i && i < count {
                    indexes.insert(i);
                }
            }
        }
        let starts: Vec<i128> = indexes.into_iter().collect();
        let mut masks = Vec::with_capacity(starts.len());
        for &index in &starts {
            let moment = origin + index * step;
            // `days[bisect_right(midnights, moment) - 1]`: before the first midnight the
            // index -1 is the last day.
            let position = midnights.partition_point(|&m| m <= moment);
            let openings = match position.checked_sub(1) {
                Some(i) => &days[i],
                None => &days[days.len() - 1],
            };
            masks.push(self.mask(openings, moment, run));
        }
        Ok((starts, masks))
    }

    /// `of_run(start)`: the masks of a run by its whole run, its start, or any part of it.
    ///
    /// # Errors
    ///
    /// The errors of [`OrderMasks::stretches`] and of [`OrderMasks::whole`].
    pub fn of_run(&mut self, start: &DateTime) -> Result<BTreeSet<u64>> {
        let masks = self.stretches(start, MINUTE, self.samples, SECOND)?.1;
        let touched = masks.iter().fold(0, |touched, mask| touched | mask);
        let whole = self.whole(start)?;
        Ok(BTreeSet::from([whole, masks[0], touched]))
    }

    /// `_whole(start)`: the mask of the whole run, which ends as in `_windows_allow_run`
    /// (`start + duration` with pendulum's addition of a `Duration`).
    ///
    /// # Errors
    ///
    /// The errors of the date-time arithmetic.
    pub fn whole(&mut self, start: &DateTime) -> Result<u64> {
        let end = if start.class == DtClass::Stdlib {
            start.add_td(&self.duration.td)?
        } else {
            start.plus_duration(&self.duration)?
        };
        let seconds = end.minus_datetime(start)?.total_seconds();
        let day = start_of_day(start)?;
        let openings = self.day(us(&day)?, &day)?;
        let begin = us(start)?;
        let run = round_int(seconds * 1e6)?.ok_or_else(|| {
            PyError::new(
                Kind::NotImplementedError,
                "a run beyond 2**127 microseconds",
            )
        })?;
        Ok(self.mask(&openings, begin, run))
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
        step: i128,
    ) -> Result<BTreeSet<u64>> {
        let span = us(now)? - us(midnight)?;
        if step == 0 {
            return Err(PyError::new(
                Kind::ZeroDivisionError,
                "integer division or modulo by zero",
            )
            .into());
        }
        let count = floor_div_128(span, step * MINUTE) + 1;
        if count <= 0 {
            return Ok(BTreeSet::new());
        }
        let total = (count - 1) * step + self.samples;
        let (starts, points) = self.stretches(midnight, MINUTE, total, SECOND)?;
        let mut masks = BTreeSet::new();
        // `range(0, count * step, step)`: `count` values of either sign of `step`.
        for k in 0..count {
            let minute = k * step;
            let first = starts.partition_point(|&s| s <= minute);
            let last = starts.partition_point(|&s| s < minute + self.samples);
            // `first - 1` is -1 before the first start: `points[-1]` and the slice
            // `points[-1:last]` (from the last point).
            let first = first.checked_sub(1).unwrap_or(points.len() - 1);
            let touched = points
                .get(first..last)
                .unwrap_or(&[])
                .iter()
                .fold(0, |touched, mask| touched | mask);
            let start = shift(
                midnight,
                &Units {
                    minutes: Num::Int(c_long(minute)?),
                    ..Units::default()
                },
                true,
            )?;
            masks.insert(self.whole(&start)?);
            masks.insert(points[first]);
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
    pub fn of_past(&mut self, midnight: &DateTime, now: &DateTime) -> Result<BTreeSet<u64>> {
        let count = us(now)? - us(midnight)?;
        if count <= 0 {
            return Ok(BTreeSet::new());
        }
        let run = self.run;
        let mut masks: BTreeSet<u64> = self
            .stretches(midnight, 1, count, run)?
            .1
            .into_iter()
            .collect();
        masks.extend(self.stretches(midnight, 1, count, SECOND)?.1);
        Ok(masks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_than_63_cycles_are_not_ported() {
        let cycles: Vec<Vec<TimeWindow>> = vec![Vec::new(); MAX_CYCLES + 1];
        let none: Option<&[TimeWindow]> = None;
        let error = OrderMasks::new(none, &cycles, 60.0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "masks of 64 cycles are not ported (at most 63)"
        );
        assert!(OrderMasks::new(none, &cycles[..MAX_CYCLES], 60.0).is_ok());
    }

    #[test]
    fn rounding_is_half_to_even() {
        assert_eq!(round_int(2.5).unwrap(), Some(2));
        assert_eq!(round_int(-2.5).unwrap(), Some(-2));
        assert_eq!(round_int(1e39).unwrap(), None);
        assert_eq!(ceil_int(-0.5).unwrap(), Some(0));
    }
}
