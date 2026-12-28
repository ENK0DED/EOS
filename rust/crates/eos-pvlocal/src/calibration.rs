//! Meter slots and daily and azimuth fits of `pvforecastakkudoktorlocal.py`.

use crate::{
    HOUR, MAX_ROWS, MINUTE, MODULE, Settings, bounds,
    local::{Frame, LocalInputs, capacities},
};
use eos_data::{
    DataError, Result, resample,
    series::Column,
    timestamp::{datetime_in, floor_div, instant_us},
};
use eos_numeric::{np, py};
use eos_pvlib::npmath::remainder;
use eos_scipy::openblas::ddot;
use eos_time::{calendar::ordinal_to_ymd, datetime::Units, timedelta::Num};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

/// Age of the last reading that is reported (`CALIBRATION_STALE_HOURS`).
const CALIBRATION_STALE_HOURS: i64 = 24;
/// The same for the snow feedback (`SNOW_FEEDBACK_STALE_HOURS`).
const SNOW_FEEDBACK_STALE_HOURS: i64 = 3;

/// The conditions reported last, kept from one update to the next: a warning once, then a
/// debug message until the condition changes. Times are UTC microseconds.
#[derive(Default)]
pub struct Reported {
    calibration_end: Cell<Option<i64>>,
    snow_end: Cell<Option<i64>>,
    /// Last known row before the gap, and whether intervals stay without a value.
    pub(crate) irradiance_gap: Cell<Option<(Option<i64>, bool)>>,
}

pub(crate) fn report<T: PartialEq>(
    last: &Cell<Option<T>>,
    state: T,
    message: std::fmt::Arguments<'_>,
) {
    let state = Some(state);
    let repeated = last.take() == state;
    last.set(state);
    let level = if repeated {
        eos_log::Level::Debug
    } else {
        eos_log::Level::Warning
    };
    eos_log::log(level, MODULE, message);
}

/// Whole UTC slots, end exclusive. All fields are microseconds.
#[derive(Debug, Clone, Copy)]
pub struct Window {
    /// First boundary.
    pub start: i64,
    /// Last boundary.
    pub end: i64,
    /// Slot duration.
    pub step: i64,
}

/// `_slot_window`: round up every lower bound and round down the last reading.
pub fn slot_window(minutes: i64, start: i64, last: i64, earliest: &[i64]) -> Option<Window> {
    let step = minutes.checked_mul(MINUTE).filter(|n| *n > 0)?;
    let first = earliest.iter().copied().fold(start, i64::max);
    let floor = floor_div(first, step).checked_mul(step)?;
    let start = if first == floor {
        first
    } else {
        floor.checked_add(step)?
    };
    let end = floor_div(last, step).checked_mul(step)?;
    (start < end).then_some(Window { start, end, step })
}

/// Cumulative production readings in kWh. Pass only valid readings, sorted by UTC instant.
pub struct Meter {
    /// Measurement key.
    pub key: String,
    /// (UTC microseconds, cumulative kWh).
    pub readings: Vec<(i64, f64)>,
}

/// Measurement store operations and conversion notices, in order.
#[derive(Debug)]
pub enum Event {
    /// Read common period of all configured keys.
    Period,
    /// Request valid stamps in this half-open interval.
    Resolution(i64, i64),
    /// Request energy by slot.
    Energy(Window),
    /// Report a failure or clear the previous one.
    Conversion(&'static str, Option<String>),
}

/// Slot totals returned by the measurement store, in kWh.
pub type Conversion<'a> = dyn Fn(&[Meter], Window) -> Result<Vec<f64>> + 'a;

/// Input of the two measurement consumers. Supply [meter_totals] for continuous readings.
pub struct Measurements<'a> {
    /// One entry per configured key, including empty meters.
    pub meters: &'a [Meter],
    /// The store can mark uncovered slots NaN or report a conversion failure.
    pub convert: &'a Conversion<'a>,
    /// Measurement events, including failure notifications.
    pub notify: &'a dyn Fn(Event),
}

/// Linear boundary interpolation and sum over continuous, cumulative PV meters.
pub fn meter_totals(meters: &[Meter], window: Window) -> Result<Vec<f64>> {
    validate(meters)?;
    let Window { start, end, step } = window;
    let span = end
        .checked_sub(start)
        .filter(|n| *n > 0)
        .ok_or_else(|| DataError::value("Invalid meter window"))?;
    if step <= 0 || span % step != 0 || span / step > MAX_ROWS as i64 {
        return Err(DataError::value("Invalid meter interval"));
    }
    let mut total = vec![0.0; (span / step) as usize];
    for m in meters {
        let readings = &m.readings;
        let at = |t: i64| {
            let i = readings.partition_point(|(time, _)| *time < t);
            let Some(&(right, b)) = readings.get(i) else {
                return f64::NAN;
            };
            if t == right {
                return b;
            }
            let Some(&(left, a)) = i.checked_sub(1).and_then(|j| readings.get(j)) else {
                return f64::NAN;
            };
            (b - a) / (right as f64 - left as f64) * (t as f64 - left as f64) + a
        };
        let mut previous = at(start);
        for (i, v) in total.iter_mut().enumerate() {
            let next = at(start + (i as i64 + 1) * step);
            *v += next - previous;
            previous = next;
        }
    }
    Ok(total)
}

fn validate(meters: &[Meter]) -> Result<()> {
    if meters.len() > 256
        || meters.iter().map(|m| m.readings.len()).sum::<usize>() > 2_000_000
        || meters.iter().any(|m| {
            m.readings.windows(2).any(|p| p[0].0 >= p[1].0)
                || m.readings
                    .iter()
                    .any(|(t, _)| t.checked_mul(1000).is_none())
        })
    {
        return Err(DataError::value("Invalid or oversized PV meter series"));
    }
    Ok(())
}

/// Common period of the meters (UTC microseconds).
#[derive(Clone, Debug)]
pub struct Common {
    /// Latest first reading.
    pub first: i64,
    /// Earliest last reading.
    pub last: i64,
    /// Meter limiting the end of the period.
    pub last_key: String,
}

/// Valid production readings shared by all meters.
pub type Period = Option<Common>;

/// Store operations used by both calibration and snow feedback.
pub trait MeterSource {
    /// Whether any production meter is configured.
    fn configured(&self) -> bool;
    /// Common period, or None if any configured meter lacks coverage.
    fn period(&self) -> Result<Period>;
    /// An on-demand store can restrict period discovery to the possible
    /// resolution windows (UTC microseconds), plus its own boundary context.
    fn period_in(&self, _range: std::ops::Range<i64>) -> Result<Period> {
        self.period()
    }
    /// Sorted valid timestamps per meter in a half-open range (UTC microseconds).
    fn stamps(&self, start: i64, end: i64) -> Result<Vec<Vec<i64>>>;
    /// Quality-aware sum per slot in kWh, with NaN for incomplete slots.
    fn energy(&self, grid: Window) -> Result<Vec<f64>>;
    /// Report a failure or clear the previous warning.
    fn conversion(&self, consumer: &'static str, error: Option<String>);
}

// Measurement.keys_last_datetime returns a zoned timestamp. Subtract calendar
// days there before snapping back to UTC slots, including on 23/25-hour days.
pub(crate) fn lookback_start(last: i64, days: i64, zone: &str) -> Result<i64> {
    let start = datetime_in(last, zone)?.subtract(&Units {
        days: Num::Int(days),
        ..Default::default()
    })?;
    instant_us(&start)
}

impl Measurements<'_> {
    /// `_pv_measurement_window`: intersection, shared by snow and calibration.
    pub fn period(&self) -> Result<Period> {
        if self.meters.is_empty() {
            return Ok(None);
        }
        validate(self.meters)?;
        (self.notify)(Event::Period);
        let mut common = Common {
            first: i64::MIN,
            last: i64::MAX,
            last_key: String::new(),
        };
        for meter in self.meters {
            let (Some(first), Some(last)) = (meter.readings.first(), meter.readings.last()) else {
                return Ok(None);
            };
            common.first = common.first.max(first.0);
            if last.0 < common.last {
                common.last = last.0;
                common.last_key.clone_from(&meter.key);
            }
        }
        Ok((common.first < common.last).then_some(common))
    }
}

impl MeterSource for Measurements<'_> {
    fn configured(&self) -> bool {
        !self.meters.is_empty()
    }

    fn period(&self) -> Result<Period> {
        self.period()
    }

    fn stamps(&self, start: i64, end: i64) -> Result<Vec<Vec<i64>>> {
        (self.notify)(Event::Resolution(start, end));
        Ok(self
            .meters
            .iter()
            .map(|meter| {
                let stamps = &meter.readings;
                let from = stamps.partition_point(|(t, _)| *t < start);
                let to = stamps.partition_point(|(t, _)| *t < end);
                stamps[from..to.max(from)].iter().map(|p| p.0).collect()
            })
            .collect())
    }

    fn energy(&self, grid: Window) -> Result<Vec<f64>> {
        (self.notify)(Event::Energy(grid));
        (self.convert)(self.meters, grid)
    }

    fn conversion(&self, consumer: &'static str, error: Option<String>) {
        (self.notify)(Event::Conversion(consumer, error));
    }
}

fn interval(series: &[Vec<i64>], native: i64) -> i64 {
    for stamps in series {
        if stamps.len() < 3 {
            return 60;
        }
        let mut deltas: Vec<_> = stamps.windows(2).map(|p| p[1].abs_diff(p[0])).collect();
        let n = deltas.len();
        let (left, &mut upper, _) = deltas.select_nth_unstable(n / 2);
        let lower = if n % 2 == 0 {
            left.iter().copied().max().unwrap_or(upper)
        } else {
            upper
        };
        if upper.saturating_add(lower) > (native * 3 * MINUTE) as u64 {
            return 60;
        }
    }
    native
}

/// `logger.info` of the calibration.
fn info(text: std::fmt::Arguments<'_>) {
    eos_log::info!(MODULE, "PVForecastAkkudoktorLocal calibration{text}");
}

/// Input of the two consumers of the meters.
pub(crate) struct Consumer<'a> {
    pub(crate) settings: &'a Settings,
    pub(crate) meters: &'a dyn MeterSource,
    pub(crate) zone: &'a str,
    /// Run start, UTC microseconds.
    pub(crate) start: i64,
    pub(crate) reported: &'a Reported,
}

impl<'a> Consumer<'a> {
    pub(crate) fn new<M: MeterSource>(inputs: &'a LocalInputs<'_, M>) -> Self {
        Self {
            settings: inputs.settings,
            meters: &inputs.measurements,
            zone: inputs.site.timezone.as_deref().unwrap_or("UTC"),
            start: inputs.start,
            reported: inputs.reported,
        }
    }

    /// Report readings that ended long before the run start.
    fn report_stale(&self, period: &Common, snow: bool) -> Result<()> {
        let hours = if snow {
            SNOW_FEEDBACK_STALE_HOURS
        } else {
            CALIBRATION_STALE_HOURS
        };
        let Common { last, last_key, .. } = period;
        if last.saturating_add(hours * HOUR) >= self.start {
            return Ok(());
        }
        let at = datetime_in(*last, self.zone)?.str()?;
        if snow {
            report(
                &self.reported.snow_end,
                *last,
                format_args!(
                    "PVForecastAkkudoktorLocal snow feedback: last PV production reading {at} is \
                     older than {hours} h - the snow coverage relies on the weather model since \
                     then."
                ),
            );
        } else {
            report(
                &self.reported.calibration_end,
                *last,
                format_args!(
                    "PVForecastAkkudoktorLocal calibration: PV production meter '{last_key}' last \
                     reported at {at}, more than {hours} h ago - calibration can only use data up \
                     to then."
                ),
            );
        }
        Ok(())
    }
}

/// The measured energy per slot from the model row at `first` on. The reason why there is
/// none is logged.
pub(crate) fn samples(
    consumer: &Consumer<'_>,
    period: &Common,
    first: i64,
    snow: bool,
) -> Result<Option<(Window, Vec<f64>)>> {
    consumer.report_stale(period, snow)?;
    let &Consumer {
        settings: s,
        meters,
        zone,
        ..
    } = consumer;
    let &Common {
        first: min, last, ..
    } = period;
    let (consumer, fallback, days) = if snow {
        (
            "PVForecastAkkudoktorLocal snow feedback",
            "weather-only snow model",
            s.lookback,
        )
    } else {
        (
            "PVForecastAkkudoktorLocal calibration",
            "uncalibrated model",
            s.history(),
        )
    };
    let failed = |e: DataError| {
        meters.conversion(
            consumer,
            Some(format!(
                "{consumer}: PV meter energy conversion failed - using the {fallback}: {}",
                e.py_str()
            )),
        );
        Ok(None)
    };
    let lower = lookback_start(last, days, zone)?;
    let minutes = match meters.stamps(min.max(lower), last) {
        Ok(stamps) => interval(&stamps, s.minutes),
        Err(e) if e.class == "NotSupported" => return failed(e),
        Err(e) => return Err(e),
    };
    let Some(grid) = slot_window(minutes, lower, last, &[first, min]) else {
        if !snow {
            info(format_args!(": measurement window too short - skipping."));
        }
        return Ok(None);
    };
    let values = match meters.energy(grid) {
        Ok(v) => v,
        Err(e) if e.is_value_error() || e.class == "NotSupported" => return failed(e),
        Err(e) => return Err(e),
    };
    meters.conversion(consumer, None);
    if !snow && !values.iter().any(|v| v.is_finite()) {
        info(format_args!(": no usable PV measurements - skipping."));
        return Ok(None);
    }
    if values.len() as i64 != (grid.end - grid.start) / grid.step {
        return Err(DataError::value("Meter slot count mismatch"));
    }
    Ok(Some((grid, values)))
}

/// Circular interpolation through bin centres, extended by one bin at each end.
pub fn interpolate_azimuth_factors(azimuth: &[f64], factors: &[f64]) -> Result<Vec<f64>> {
    bounds(azimuth.len(), 1)?;
    let n = factors.len();
    if !(1..=360).contains(&n) {
        return Err(DataError::value("Invalid number of azimuth bins"));
    }
    if n == 1 {
        return Ok(vec![factors[0]; azimuth.len()]);
    }
    let width = 360.0 / n as f64;
    let mut x: Vec<_> = (0..n).map(|i| (i as f64 + 0.5) * width).collect();
    x.push(x[0] + 360.0);
    x.insert(0, x[n - 1] - 360.0);
    let mut y = vec![factors[n - 1]];
    y.extend_from_slice(factors);
    y.push(factors[0]);
    let query: Vec<_> = azimuth
        .iter()
        .map(|&a| {
            if a.is_finite() {
                remainder(a, 360.0)
            } else {
                0.0
            }
        })
        .collect();
    np::interp_array(&query, &x, &y).map_err(|e| DataError::value(e.to_string()))
}

/// `_fit_azimuth_factors`: shrink sparse bins toward the global factor, then
/// restore the target energy after interpolation, subject to the configured limits.
pub fn fit_azimuth_factors(
    s: &Settings,
    model: &[f64],
    actual: &[f64],
    azimuth: &[f64],
    global: f64,
) -> Result<Vec<f64>> {
    if s.width == 0 {
        return Ok(vec![global]);
    }
    bounds(model.len(), 1)?;
    if model.len() != actual.len() || model.len() != azimuth.len() {
        return Err(DataError::value("Calibration length mismatch"));
    }
    let n = (360.0 / s.width as f64).round_ties_even() as usize;
    // Only the two energy totals per bin enter the regularized fit.
    let mut bins = vec![(Vec::new(), Vec::new()); n];
    for ((&m, &a), &angle) in model.iter().zip(actual).zip(azimuth) {
        let i = (remainder(angle, 360.0) / (360.0 / n as f64)) as usize;
        let bin = &mut bins[i.min(n - 1)];
        bin.0.push(m);
        bin.1.push(a);
    }
    let clip = |v| np::clip(v, s.min, s.max);
    let mut factors: Vec<_> = bins
        .into_iter()
        .map(|(weight, measured)| {
            let (weight, measured) = (np::sum(&weight), np::sum(&measured));
            let shape = if weight > 0.0 {
                let raw = measured / (weight * global);
                (weight * raw + s.prior) / (weight + s.prior)
            } else {
                1.0
            };
            clip(global * shape)
        })
        .collect();
    let target = global * np::sum(model);
    for _ in 0..8 {
        let energy = ddot(model, &interpolate_azimuth_factors(azimuth, &factors)?);
        if energy <= 0.0 {
            break;
        }
        let correction = target / energy;
        let mut close = true;
        for f in &mut factors {
            let next = clip(*f * correction);
            close &= (next - *f).abs() <= 1e-8 + 1e-6 * f.abs();
            *f = next;
        }
        if close {
            break;
        }
    }
    Ok(factors)
}

struct Sample {
    day: i64,
    /// Time of day, counted in slots from the start of the grid.
    slot: i64,
    model: f64,
    actual: f64,
    angle: f64,
}

/// Compensated sum of the pandas groups.
#[derive(Default)]
pub(crate) struct Sum {
    pub(crate) value: f64,
    error: f64,
}
impl Sum {
    pub(crate) fn add(&mut self, v: f64) {
        let y = v - self.error;
        let t = self.value + y;
        self.error = t - self.value - y;
        self.value = t;
    }
}

/// `Series.quantile(0.75)`, NaN without values.
fn upper_quartile(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<_> = values.collect();
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let q = (values.len() - 1) as f64 * 0.75;
    let (a, b) = (values[q.floor() as usize], values[q.ceil() as usize]);
    if q.fract() < 0.5 {
        a + (b - a) * q.fract()
    } else {
        b - (b - a) * (1.0 - q.fract())
    }
}

struct Day {
    ratio: f64,
    /// Enough modelled energy to tell an outage from the weather.
    candidate: bool,
    /// A slot of the day has no known irradiance.
    gap: bool,
    judged: bool,
}

/// The known hours of a gap day can be the shaded or the unshaded ones, whose ratio is no
/// measure for a whole day. Convert it with the same hours of the complete healthy days.
fn judge_gap_days(s: &Settings, samples: &[Sample], days: &mut BTreeMap<i64, Day>, minimum: f64) {
    let complete = |d: &Day| d.candidate && !d.gap;
    let limit = upper_quartile(days.values().filter(|d| complete(d)).map(|d| d.ratio)) * s.outage;
    // Modelled and measured energy by slot.
    let mut usual = BTreeMap::<i64, (Sum, Sum)>::new();
    // Modelled, measured, usual and expected energy by gap day.
    let mut known = BTreeMap::<i64, [Sum; 4]>::new();
    for row in samples {
        if days
            .get(&row.day)
            .is_some_and(|d| complete(d) && d.ratio >= limit)
        {
            let (model, actual) = usual.entry(row.slot).or_default();
            model.add(row.model);
            actual.add(row.actual);
        }
    }
    for row in samples {
        if days.get(&row.day).is_some_and(|d| d.gap)
            && let Some((model, actual)) = usual.get(&row.slot)
        {
            let expected = row.model * (actual.value / model.value);
            let sums = known.entry(row.day).or_default();
            for (sum, v) in sums
                .iter_mut()
                .zip([row.model, row.actual, model.value, expected])
            {
                sum.add(v);
            }
        }
    }
    let (model, actual): (Vec<_>, Vec<_>) = usual.values().map(|(m, a)| (m.value, a.value)).unzip();
    let total = np::sum(&model);
    let ratio = np::sum(&actual) / total;
    for (day, [model, actual, usual, expected]) in &known {
        if let Some(day) = days.get_mut(day).filter(|_| expected.value > 0.0) {
            day.ratio = ratio * actual.value / expected.value;
            // Little energy also compared with the same hours: a low-yield day.
            day.judged &= day.candidate || model.value / usual.value * total >= minimum;
        }
    }
}

/// Days without a probable outage. `gaps` are the days with unknown irradiance. The other
/// days are logged.
fn healthy_days(
    s: &Settings,
    samples: &[Sample],
    gaps: &BTreeSet<i64>,
    capacity: f64,
) -> BTreeSet<i64> {
    let mut energy = BTreeMap::<i64, (Sum, Sum)>::new();
    for row in samples {
        let (model, actual) = energy.entry(row.day).or_default();
        model.add(row.model);
        actual.add(row.actual);
    }
    let minimum = py::max(0.5 * capacity / 1000.0, 1.0);
    let mut days: BTreeMap<_, _> = energy
        .into_iter()
        .map(|(day, (model, actual))| {
            let ratio = actual.value / model.value;
            let candidate = model.value >= minimum && ratio.is_finite();
            let gap = gaps.contains(&day);
            let judged = candidate || gap;
            (
                day,
                Day {
                    ratio,
                    candidate,
                    gap,
                    judged,
                },
            )
        })
        .collect();
    let mut healthy: BTreeSet<_> = days.keys().copied().collect();
    if days.values().any(|d| d.gap) {
        judge_gap_days(s, samples, &mut days, minimum);
    }
    let candidates = || days.values().filter(|d| d.candidate);
    if candidates().count() < s.healthy {
        return healthy;
    }
    let reference = upper_quartile(candidates().map(|d| d.ratio));
    let limit = reference * s.outage;
    let outage: BTreeSet<_> = days
        .iter()
        .filter_map(|(&day, d)| (d.judged && d.ratio < limit).then_some(day))
        .collect();
    // Bridge only an isolated gap, using the original outage set.
    healthy.retain(|d| {
        !(outage.contains(d) || (outage.contains(&(d - 1)) && outage.contains(&(d + 1))))
    });
    if healthy.len() < days.len() {
        let excluded: Vec<_> = days
            .keys()
            .filter(|day| !healthy.contains(day))
            .map(|&day| {
                let (year, month, day) = ordinal_to_ymd(day);
                format!("{year:04}-{month:02}-{day:02}")
            })
            .collect();
        info(format_args!(
            ": excluded probable outage/curtailment days [{}] (healthy reference {reference:.3}).",
            excluded.join(", ")
        ));
    }
    healthy
}

fn day(time: i64, zone: &str) -> Result<i64> {
    Ok(datetime_in(time, zone)?.n.ordinal())
}

/// Global production ratio and the per-azimuth factors.
pub struct Fit {
    /// Ratio after the global clamp.
    pub global: f64,
    /// Bin centres after energy normalization.
    pub factors: Vec<f64>,
}

/// `_fit_calibration`: use only slots in the intersection of model and meter
/// history. The caller shares the meter period with snow feedback.
pub(crate) fn fit(
    consumer: &Consumer<'_>,
    frame: &Frame,
    period: Option<&Common>,
    capacity: f64,
) -> Result<Option<Fit>> {
    let &Consumer {
        settings: s, zone, ..
    } = consumer;
    if !s.calibrate || frame.times.is_empty() {
        return Ok(None);
    }
    if !consumer.meters.configured() {
        info(format_args!(
            " is enabled but measurement.pv_production_emr_keys is not configured - skipping."
        ));
        return Ok(None);
    }
    let Some(period) = period else {
        info(format_args!(": no PV measurements yet - skipping."));
        return Ok(None);
    };
    let starts = frame.starts(s)?;
    let Some((grid, energy)) = samples(consumer, period, starts[0], false)? else {
        return Ok(None);
    };
    let minutes = grid.step / MINUTE;
    let too_few = |count: usize| {
        info(format_args!(
            ": only {count} usable {minutes}-minute intervals - skipping."
        ));
        Ok(None)
    };
    let from = starts.partition_point(|&t| t < grid.start);
    let to = starts.partition_point(|&t| t < grid.end);
    if from == to {
        return too_few(0);
    }
    // Slice before resampling: even centuries between weather rows never expand the grid.
    let mean = |values: &[f64]| {
        resample::mean(
            &starts[from..to],
            &Column::Float(values[from..to].to_vec()),
            grid.step,
            0,
        )
    };
    let ac = mean(&frame.ac)?;
    let angle = mean(&frame.azimuth)?;
    let hours = grid.step as f64 / HOUR as f64;
    let floor = py::max(0.02 * capacity / 1000.0 * hours, 0.05 * hours);
    let slots = 24 * HOUR / grid.step;
    let mut gaps = BTreeSet::new();
    let mut samples = Vec::new();
    let mut snowy = 0;
    for ((t, power), angle) in ac
        .index
        .into_iter()
        .zip(ac.values.as_floats())
        .zip(angle.values.as_floats())
    {
        let slot = (t - grid.start) / grid.step;
        let model = power / 1000.0 * hours;
        let actual = energy[slot as usize];
        let rows =
            starts.partition_point(|&v| v < t)..starts.partition_point(|&v| v < t + grid.step);
        if frame.lacks_irradiance(rows.clone()) {
            gaps.insert(day(t, zone)?);
            continue;
        }
        if !model.is_finite()
            || !actual.is_finite()
            || !angle.is_finite()
            || model <= floor
            || actual < 0.0
        {
            continue;
        }
        if let Some(snow) = &frame.possible
            && snow[rows].contains(&true)
        {
            snowy += 1;
            continue;
        }
        samples.push(Sample {
            day: day(t, zone)?,
            slot: slot % slots,
            model,
            actual,
            angle,
        });
    }
    if snowy > 0 {
        info(format_args!(
            ": excluded {snowy} {minutes}-minute intervals with possible snow on the modules."
        ));
    }
    let mut first = day(lookback_start(grid.end, s.days, zone)?, zone)?;
    if s.filter {
        let healthy = healthy_days(s, &samples, &gaps, capacity);
        samples.retain(|v| healthy.contains(&v.day));
        if healthy.range(first..).count() < s.healthy {
            first = healthy
                .iter()
                .rev()
                .nth(s.healthy - 1)
                .copied()
                .unwrap_or(i64::MIN);
        }
    } else {
        samples.retain(|v| v.day >= first);
    }
    let recent = || samples.iter().filter(|v| v.day >= first);
    let (m, a): (Vec<_>, Vec<_>) = recent().map(|v| (v.model, v.actual)).unzip();
    if (m.len() as i64) * grid.step < 12 * HOUR {
        return too_few(m.len());
    }
    let total = np::sum(&m);
    if total <= 0.0 {
        return Ok(None);
    }
    let global = np::clip(np::sum(&a) / total, s.min, s.max);
    let model: Vec<_> = samples.iter().map(|v| v.model).collect();
    let actual: Vec<_> = samples.iter().map(|v| v.actual).collect();
    let angles: Vec<_> = samples.iter().map(|v| v.angle).collect();
    let factors = fit_azimuth_factors(s, &model, &actual, &angles, global)?;
    let count = m.len();
    if factors.len() == 1 {
        info(format_args!(
            ": global factor {global:.3} from {count} {minutes}-minute intervals."
        ));
    } else {
        // How much of the bias the fit removes on its own training window.
        let angles: Vec<_> = recent().map(|v| v.angle).collect();
        let scale = interpolate_azimuth_factors(&angles, &factors)?;
        let error = |scale: &dyn Fn(usize) -> f64| {
            let errors: Vec<_> = m
                .iter()
                .zip(&a)
                .enumerate()
                .map(|(i, (m, a))| (m * scale(i) - a).abs())
                .collect();
            np::sum(&errors) / count as f64
        };
        info(format_args!(
            " over {count} intervals: global factor {global:.3}, {} azimuth bins at \
             {minutes}-minute measurement resolution, MAE {:.3} -> {:.3} kWh per interval",
            factors.len(),
            error(&|_| 1.0),
            error(&|i| scale[i])
        ));
    }
    Ok(Some(Fit { global, factors }))
}

/// Fit a stand-alone model frame on the common PV meter history.
pub fn fit_calibration(inputs: &LocalInputs<'_>, frame: &Frame) -> Result<Option<Fit>> {
    fit(
        &Consumer::new(inputs),
        frame,
        inputs.measurements.period()?.as_ref(),
        capacities(inputs.planes).0,
    )
}

/// `_apply_calibration`: preserve each local day's calibrated energy before clipping AC.
pub fn apply_calibration(
    frame: &mut Frame,
    factors: &[f64],
    capacity: f64,
    global: Option<f64>,
    zone: &str,
) -> Result<()> {
    frame.validate()?;
    if frame.dc.len() != frame.times.len() {
        return Err(DataError::value("Missing DC power for calibration"));
    }
    let mut scale = interpolate_azimuth_factors(&frame.azimuth, factors)?;
    if let Some(global) = global {
        let mut groups = BTreeMap::<i64, Vec<usize>>::new();
        for (i, &time) in frame.times.iter().enumerate() {
            groups.entry(day(time, zone)?).or_default().push(i);
        }
        for indices in groups.values() {
            // The total of a day with unknown irradiance is not known. Its other rows
            // keep the factors of their azimuth.
            if indices.iter().any(|&i| frame.lacks_irradiance(i..i + 1)) {
                continue;
            }
            let ac: Vec<_> = indices.iter().map(|&i| frame.ac[i]).collect();
            let shape: Vec<_> = indices.iter().map(|&i| scale[i]).collect();
            let model = np::sum(&ac);
            let shaped = ddot(&ac, &shape);
            if model > 0.0 && shaped > 0.0 {
                for &i in indices {
                    scale[i] *= global * model / shaped;
                }
            }
        }
    }
    for ((ac, dc), factor) in frame.ac.iter_mut().zip(&mut frame.dc).zip(scale) {
        *ac *= factor;
        *dc *= factor;
        if capacity > 0.0 && *ac > capacity {
            *ac = capacity;
        }
    }
    Ok(())
}

#[test]
fn meter_budget_preserves_uncalibrated_and_weather_only_forecasts() {
    struct Dense {
        resolution_limit: bool,
        warning: std::cell::RefCell<Option<String>>,
    }
    impl MeterSource for Dense {
        fn configured(&self) -> bool {
            true
        }
        fn period(&self) -> Result<Period> {
            Ok(Some(Common {
                first: 0,
                last: 24 * HOUR,
                last_key: "pv".into(),
            }))
        }
        fn stamps(&self, _: i64, _: i64) -> Result<Vec<Vec<i64>>> {
            if self.resolution_limit {
                Err(DataError::not_supported("Too many meter readings"))
            } else {
                Ok(vec![vec![0, HOUR]])
            }
        }
        fn energy(&self, _: Window) -> Result<Vec<f64>> {
            Err(DataError::not_supported("Too many meter readings"))
        }
        fn conversion(&self, _: &'static str, warning: Option<String>) {
            self.warning.replace(warning);
        }
    }
    let settings = Settings::new(&eos_coremodel::pyjson::loads("{}").unwrap()).unwrap();
    for resolution_limit in [true, false] {
        let meters = Dense {
            resolution_limit,
            warning: Default::default(),
        };
        for (snow, fallback) in [
            (false, "uncalibrated model"),
            (true, "weather-only snow model"),
        ] {
            let consumer = Consumer {
                settings: &settings,
                meters: &meters,
                zone: "UTC",
                start: 0,
                reported: &Reported::default(),
            };
            let period = meters.period().unwrap().unwrap();
            assert!(samples(&consumer, &period, 0, snow).unwrap().is_none());
            assert!(meters.warning.take().unwrap().contains(fallback));
        }
    }
}
