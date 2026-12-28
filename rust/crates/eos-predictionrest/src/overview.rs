//! `server/rest/predictionoverview.py`: forecasts, measurements and plans for an overview of
//! the coming days, in one read-only answer.
//!
//! [`build`] is a pure function of the settings it needs ([`Settings`]), the stored series
//! ([`Source`]) and what the rest of the server knows ([`Extras`]). Times inside are UTC
//! nanoseconds, like the pandas indexes of the reference. A series that is too long to
//! serialize is refused, like in the other prediction reads. Nothing is stored, downloaded
//! or created.

pub(super) mod stores;

use std::collections::{BTreeMap, HashMap};

use eos_config::base::attr;
use eos_data::{
    DataError, Result as DataResult, resample,
    series::{Column, Series as Stored},
    timestamp::{datetime_utc, parse_datetime_in},
};
use eos_numeric::{np, py};
use eos_pydantic::value::{Dict, Value};
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::start_of_day,
    timedelta::Num,
    tz::TzArg,
};

use super::object;

const NS: i64 = 1_000_000_000;
const HOUR: i64 = 3600 * NS;
/// An hour without sun in the forecast counts as night when the plant also measures about
/// nothing (inverter standby), so the night does not water down the accuracy of a PV forecast.
const NIGHT_POWER_W: f64 = 5.0;
/// The residual-load price model writes its quantiles next to its data; older ones are not
/// shown.
const PRICE_BAND_MAX_AGE: i64 = 3 * HOUR;
const PRICE_BAND_PROVIDER: &str = "ElecPriceResidualLoad";
const PRICE_BAND_LEVELS: [(&str, &str); 5] = [
    ("0.1", "p10"),
    ("0.25", "p25"),
    ("0.5", "p50"),
    ("0.75", "p75"),
    ("0.9", "p90"),
];
/// The provider whose learning state the overview shows.
pub const ADAPTIVE_PV_PROVIDER: &str = "PVForecastAdaptiveAkkudoktor";
/// The provider whose stored absences the overview shows.
pub const PRESENCE_PROVIDER: &str = "PresenceHistory";
/// The battery modes, the one named first when a slot shows more than one in front.
const MODES: [&str; 13] = [
    "forced_charge",
    "forced_discharge",
    "non_export",
    "idle",
    "self_consumption",
    "peak_shaving",
    "grid_support_export",
    "grid_support_import",
    "frequency_regulation",
    "ramp_rate_control",
    "reserve_backup",
    "outage_supply",
    "fault",
];
const DEFAULT_MODE: &str = "self_consumption";
/// The measured series of the plan pages are drawn per quarter hour.
const SAMPLE_INTERVAL: i64 = 15 * 60 * NS;

/// Stored forecast values of one answer, as in the other prediction reads.
const MAX_POINTS: usize = 500_000;

/// One configured battery.
#[derive(Debug, Clone, Default)]
pub struct Battery {
    /// Device id.
    pub id: String,
    /// `measurement_key_soc_factor`.
    pub soc_key: String,
    /// `min_soc_percentage`.
    pub min_soc: Option<f64>,
    /// `max_soc_percentage`.
    pub max_soc: Option<f64>,
}

/// One thermal zone.
#[derive(Debug, Clone, Default)]
pub struct Zone {
    /// Zone id.
    pub id: String,
    /// `presence_area_id`.
    pub presence_area: Option<String>,
    /// `room_temperature_measurement_key`.
    pub room_key: Option<String>,
    /// `outdoor_temperature_measurement_key`.
    pub outdoor_key: Option<String>,
}

/// The settings the overview reads.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// `general.timezone`, `UTC` without one.
    pub timezone: String,
    /// The selected provider of each prediction section, if any.
    pub providers: BTreeMap<String, String>,
    /// `measurement.pv_production_emr_keys`.
    pub pv_meters: Vec<String>,
    /// `measurement.load_emr_keys`.
    pub load_meters: Vec<String>,
    /// Names of the PV planes by their measurement key.
    pub plane_names: HashMap<String, String>,
    /// The batteries in the order of the configuration.
    pub batteries: Vec<Battery>,
    /// Power measurement keys of the heat sources by id.
    pub heat_sources: Vec<(String, Option<String>)>,
    /// The thermal zones in the order of the configuration.
    pub zones: Vec<Zone>,
}

/// Slots of a plan with their columns; NaN is a missing value.
#[derive(Debug, Clone, Default)]
pub struct Slots {
    /// Slot starts, see [`stamp`].
    pub index: Vec<i64>,
    /// The columns by name.
    pub columns: HashMap<String, Vec<f64>>,
}

/// One interval of a heat plan.
#[derive(Debug, Clone, Copy)]
pub struct HeatInterval {
    /// Start, see [`stamp`].
    pub start: i64,
    /// Planned room temperature.
    pub target_c: f64,
    /// Probability of a defrost, if the heat source has a defrost model.
    pub defrost_probability: Option<f64>,
    /// Electric power the defrosts add.
    pub defrost_extra_w: Option<f64>,
}

/// The heat plan of one zone.
#[derive(Debug, Clone)]
pub struct HeatPlan {
    /// Thermal zone.
    pub zone_id: String,
    /// Plan id: the heat source, `@` and the time of the plan.
    pub plan_id: String,
    /// The intervals.
    pub intervals: Vec<HeatInterval>,
}

/// The latest optimization.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// Time of the optimization, see [`stamp`].
    pub generated_at: i64,
    /// Total costs over the horizon.
    pub total_costs: f64,
    /// `optimization_solution().solution`.
    pub solution: Slots,
    /// `optimization_solution().prediction`.
    pub prediction: Slots,
    /// Code and message of the warnings.
    pub warnings: Vec<(String, String)>,
    /// The heat plans.
    pub heat: Vec<HeatPlan>,
}

/// The stored series and documents. Each is asked for only if the answer shows it: the
/// status and the absences are files that a read may move or lock.
pub trait Source {
    /// The stored forecast of a key in `[start, end)`; `None` if no enabled provider has it.
    ///
    /// # Errors
    /// Storage errors and ranges beyond the limits.
    fn prediction(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Stored>>;

    /// The stored measurement of a key in `[start, end)`; `None` for an unknown key.
    ///
    /// # Errors
    /// As [`Source::prediction`].
    fn measurement(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Stored>>;

    /// The energy per hour of the meters.
    ///
    /// # Errors
    /// A `ValueError` for meters that give no energy, storage errors.
    fn meters(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Vec<Vec<f64>>>;

    /// The quantile file of the price model as text, `None` without a file.
    ///
    /// # Errors
    /// An unreadable or oversize file.
    fn price_band(&mut self) -> std::io::Result<Option<String>>;

    /// The stored status of the adaptive PV forecast, `None` without one or if it cannot be
    /// read (with a warning).
    fn learning(&mut self) -> Option<Value>;

    /// The summary of the stored absences, `None` if they cannot be read (with a warning).
    fn absences(&mut self) -> Option<Value>;

    /// A warning for the log of the server.
    fn warn(&mut self, message: &str);
}

/// `moment.timestamp()` as whole seconds and nanoseconds, the fraction of the float rounded.
fn seconds(moment: &DateTime) -> DataResult<(i64, i64)> {
    let seconds = moment.timestamp()?;
    let whole = seconds.trunc();
    let fraction = py::round_digits(seconds - whole, 9);
    // Both parts are far inside i64: the years 1 to 9999 are 3e11 seconds.
    #[allow(clippy::cast_possible_truncation)]
    Ok((whole as i64, (fraction * 1e9) as i64))
}

/// `pd.Timestamp(moment.timestamp(), unit="s")` in nanoseconds. They reach from 1677 to
/// 2262. A time beyond is the first or last one, which compares with every time of an answer
/// as the original does.
///
/// # Errors
/// A date-time without a time stamp.
pub fn stamp(moment: &DateTime) -> DataResult<i64> {
    let (whole, fraction) = seconds(moment)?;
    Ok(whole.saturating_mul(NS).saturating_add(fraction))
}

/// `_instant_ms`: milliseconds, `None` for a time beyond the nanoseconds of pandas.
fn instant_ms(moment: &DateTime) -> Option<Value> {
    let (whole, fraction) = seconds(moment).ok()?;
    let ns = whole.checked_mul(NS)?.checked_add(fraction)?;
    Some(millis(ns))
}

/// `//` by a positive constant.
fn floor(value: i64, by: i64) -> i64 {
    py::floor_div_int(value, by).unwrap_or_default()
}

/// `_millis`.
fn millis(ns: i64) -> Value {
    Value::from(floor(ns, 1_000_000))
}

/// `round(float(value), digits)`.
fn rounded(value: f64, digits: usize) -> Value {
    Value::Float(py::round_digits(value, digits))
}

fn maybe(value: Option<Value>) -> Value {
    value.unwrap_or(Value::None)
}

/// A `pandas.Series` of finite floats on a sorted, unique index.
#[derive(Debug, Clone, Default)]
struct Series {
    index: Vec<i64>,
    values: Vec<f64>,
}

impl Settings {
    fn provider(&self, prediction: &str) -> Option<&str> {
        self.providers.get(prediction).map(String::as_str)
    }
}

impl Series {
    /// `_clean(series)`, `None` for no data.
    fn clean(stored: &Stored) -> Option<Self> {
        let mut last: BTreeMap<i64, f64> = BTreeMap::new();
        let values = stored.values.to_numeric().as_floats();
        for (us, value) in stored.index.iter().zip(values) {
            if value.is_finite() {
                last.insert(us.saturating_mul(1000), value);
            }
        }
        Self::from_pairs(last)
    }

    fn from_pairs(pairs: impl IntoIterator<Item = (i64, f64)>) -> Option<Self> {
        let (index, values): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
        (!index.is_empty()).then_some(Self { index, values })
    }

    fn iter(&self) -> impl Iterator<Item = (i64, f64)> {
        self.index.iter().copied().zip(self.values.iter().copied())
    }

    fn last(&self) -> Option<(i64, f64)> {
        Some((*self.index.last()?, *self.values.last()?))
    }

    /// The part in `[first, end)`.
    fn between(&self, first: i64, end: i64) -> (&[i64], &[f64]) {
        let from = self.index.partition_point(|t| *t < first);
        let to = self.index.partition_point(|t| *t < end).max(from);
        (&self.index[from..to], &self.values[from..to])
    }

    fn at(&self, time: i64) -> Option<f64> {
        let i = self.index.binary_search(&time).ok()?;
        Some(self.values[i])
    }

    fn scaled(&self, scale: f64) -> Self {
        Self {
            index: self.index.clone(),
            values: self.values.iter().map(|v| v * scale).collect(),
        }
    }

    /// `resample(step, origin=origin).mean().dropna()`.
    fn mean(&self, step: i64, origin: i64) -> DataResult<Self> {
        let index: Vec<_> = self.index.iter().map(|t| floor(*t, 1000)).collect();
        let means = resample::mean(
            &index,
            &Column::Float(self.values.clone()),
            step / 1000,
            origin / 1000,
        )?;
        let pairs = means.index.iter().zip(means.values.as_floats());
        let (index, values) = pairs
            .filter(|(_, value)| !value.is_nan())
            .map(|(us, value)| (us * 1000, value))
            .unzip();
        Ok(Self { index, values })
    }

    /// `_points(series, digits, scale)`.
    fn points(&self, digits: i64, scale: f64) -> Value {
        Value::List(
            self.iter()
                .map(|(time, value)| {
                    let value = np::round_digits(value * scale, digits);
                    Value::Tuple(vec![millis(time), Value::Float(value)])
                })
                .collect(),
        )
    }
}

fn points(series: Option<&Series>, digits: i64, scale: f64) -> Value {
    maybe(
        series
            .filter(|series| !series.index.is_empty())
            .map(|series| series.points(digits, scale)),
    )
}

/// The median distance of the slots (`np.median(np.diff(index))`), `None` for one slot.
fn median_step(index: &[i64]) -> Option<i64> {
    let mut steps: Vec<_> = index.windows(2).map(|pair| pair[1] - pair[0]).collect();
    steps.sort_unstable();
    let middle = steps.len() / 2;
    let upper = *steps.get(middle)?;
    Some(if steps.len() % 2 == 1 {
        upper
    } else {
        (steps[middle - 1] + upper) / 2
    })
}

/// Forecast and measurement of the compared hours.
struct Pairs {
    forecast: Vec<f64>,
    measured: Vec<f64>,
}

impl Pairs {
    /// Mean absolute error and mean error.
    fn errors(&self) -> (f64, f64) {
        let error: Vec<_> = self
            .forecast
            .iter()
            .zip(&self.measured)
            .map(|(forecast, measured)| forecast - measured)
            .collect();
        let absolute: Vec<_> = error.iter().map(|e| e.abs()).collect();
        (np::mean(&absolute), np::mean(&error))
    }

    fn samples(&self) -> Value {
        Value::from(i64::try_from(self.forecast.len()).unwrap_or(i64::MAX))
    }

    /// `_accuracy`.
    fn accuracy(&self) -> Value {
        let (absolute, bias) = self.errors();
        object([
            ("mean_abs_error", rounded(absolute, 1)),
            ("bias", rounded(bias, 1)),
            ("samples", self.samples()),
            ("mean_measured", rounded(np::mean(&self.measured), 1)),
        ])
    }

    /// `_day_energy`.
    fn energy(&self) -> Value {
        let (absolute, bias) = self.errors();
        object([
            ("forecast_kwh", rounded(np::sum(&self.forecast) / 1000.0, 2)),
            ("measured_kwh", rounded(np::sum(&self.measured) / 1000.0, 2)),
            ("mean_abs_error_w", rounded(absolute, 1)),
            ("bias_w", rounded(bias, 1)),
            ("samples", self.samples()),
        ])
    }

    fn temperature(&self) -> Value {
        let (absolute, bias) = self.errors();
        object([
            ("mean_abs_error_k", rounded(absolute, 2)),
            ("bias_k", rounded(bias, 2)),
            ("samples", self.samples()),
        ])
    }
}

/// The period of one answer and the data it reads.
struct Window<'a> {
    now: i64,
    /// Starts of the local days from `-first_day` to `last_day + 1`.
    days: Vec<i64>,
    first_day: usize,
    bounds: (DateTime, DateTime),
    source: &'a mut dyn Source,
    measured: HashMap<String, Option<Series>>,
    /// Points the answer may still have.
    budget: usize,
}

impl Window<'_> {
    /// Start of the local day `offset` days from today.
    fn day(&self, offset: i64) -> i64 {
        let first = i64::try_from(self.first_day).unwrap_or(0);
        usize::try_from(offset + first)
            .ok()
            .and_then(|i| self.days.get(i))
            .copied()
            .unwrap_or(i64::MAX)
    }

    fn start(&self) -> i64 {
        self.day(-i64::try_from(self.first_day).unwrap_or(0))
    }

    /// The days from today on that the answer covers.
    fn last_day(&self) -> i64 {
        i64::try_from(self.days.len() - self.first_day).unwrap_or(1) - 1
    }

    fn end(&self) -> i64 {
        self.day(self.last_day())
    }

    fn charge(&mut self, series: Option<Stored>) -> DataResult<Option<Series>> {
        let Some(stored) = series else {
            return Ok(None);
        };
        self.budget = self.budget.checked_sub(stored.len()).ok_or_else(|| {
            DataError::not_supported("Prediction overview too large to serialize")
        })?;
        Ok(Series::clean(&stored))
    }

    fn prediction(&mut self, key: &str) -> DataResult<Option<Series>> {
        let stored = self
            .source
            .prediction(key, &self.bounds.0, &self.bounds.1)?;
        self.charge(stored)
    }

    fn measurement(&mut self, key: Option<&str>) -> DataResult<Option<Series>> {
        let Some(key) = key.filter(|key| !key.is_empty()) else {
            return Ok(None);
        };
        if let Some(known) = self.measured.get(key) {
            return Ok(known.clone());
        }
        let stored = self
            .source
            .measurement(key, &self.bounds.0, &self.bounds.1)?;
        // Only means per quarter hour or longer are answered, not the readings.
        let series = stored.as_ref().and_then(Series::clean);
        self.measured.insert(key.to_owned(), series.clone());
        Ok(series)
    }

    /// `_mean(measurement, "15min")`.
    fn sampled(&mut self, key: Option<&str>) -> DataResult<Option<Series>> {
        self.measurement(key)?
            .map(|series| series.mean(SAMPLE_INTERVAL, 0))
            .transpose()
    }

    /// Mean power per hour of energy meters; their sum, only for hours all of them cover.
    fn meter_power(&mut self, keys: &[String]) -> DataResult<Option<Series>> {
        let mut distinct: Vec<String> = Vec::new();
        for key in keys {
            if !distinct.contains(key) {
                distinct.push(key.clone());
            }
        }
        if distinct.is_empty() {
            return Ok(None);
        }
        let energy = match self
            .source
            .meters(&distinct, &self.bounds.0, &self.bounds.1)
        {
            Ok(energy) => energy,
            Err(error) if error.is_value_error() => {
                self.source.warn(&format!(
                    "Prediction overview: meters {} give no energy ({})",
                    distinct.join(", "),
                    error.py_str()
                ));
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut total = vec![0.0; energy.iter().map(Vec::len).min().unwrap_or(0)];
        for (i, meter) in energy.iter().enumerate() {
            for (sum, value) in total.iter_mut().zip(meter) {
                *sum = if i == 0 { *value } else { *sum + *value };
            }
        }
        let start = self.start();
        Ok(Series::from_pairs(
            total
                .into_iter()
                .enumerate()
                .map(|(i, kwh)| {
                    let hours = i64::try_from(i).unwrap_or(i64::MAX);
                    (
                        start.saturating_add(hours.saturating_mul(HOUR)),
                        kwh * 1000.0,
                    )
                })
                .filter(|(_, power)| power.is_finite()),
        ))
    }

    fn hourly(&self, series: Option<&Series>) -> DataResult<Option<Series>> {
        series
            .map(|series| series.mean(HOUR, self.start()))
            .transpose()
    }

    /// `_compare`: the hours of `[first, last)` that are over and have both values.
    fn compare(&self, series: &Compared, first: i64, last: i64) -> Option<Pairs> {
        let (forecast, measured) = (series.forecast.as_ref()?, series.measured.as_ref()?);
        let mut pairs = Pairs {
            forecast: Vec::new(),
            measured: Vec::new(),
        };
        let (index, values) = forecast.between(first, last);
        for (time, value) in index.iter().zip(values) {
            if *time > self.now - HOUR {
                break;
            }
            let Some(real) = measured.at(*time) else {
                continue;
            };
            if series.daylight && *value <= 0.0 && real <= NIGHT_POWER_W {
                continue;
            }
            pairs.forecast.push(*value);
            pairs.measured.push(real);
        }
        (!pairs.forecast.is_empty()).then_some(pairs)
    }

    fn accuracy(&self, series: &Compared) -> Value {
        maybe(
            self.compare(series, self.start(), self.end())
                .map(|pairs| pairs.accuracy()),
        )
    }

    /// `_daily_energy`: forecast energy of every day from today on, from hourly mean power.
    fn daily_energy(&self, hourly: Option<&Series>, raw: Option<&Series>) -> Value {
        let mut rows = Vec::new();
        for offset in 0..self.last_day() {
            let (first, last) = (self.day(offset), self.day(offset + 1));
            let part = hourly.map_or(&[][..], |series| series.between(first, last).1);
            if part.is_empty() {
                continue;
            }
            let other = raw
                .map(|series| series.between(first, last).1)
                .filter(|part| !part.is_empty())
                .map(|part| rounded(np::sum(part) / 1000.0, 2));
            // Days last whole or half hours; `round` takes the even hour of a half one.
            let hours = 2 * (last - first) / HOUR;
            let hours = if hours % 4 == 1 {
                hours / 2
            } else {
                (hours + 1) / 2
            };
            rows.push(object([
                ("day", millis(first)),
                ("forecast_kwh", rounded(np::sum(part) / 1000.0, 2)),
                ("without_learning_kwh", maybe(other)),
                (
                    "complete",
                    Value::Bool(i64::try_from(part.len()).unwrap_or(i64::MAX) >= hours),
                ),
            ]));
        }
        Value::List(rows)
    }

    /// `_measured_today`.
    fn measured_today(&self, measured: Option<&Series>) -> Value {
        let today = measured.map_or(&[][..], |series| series.between(self.day(0), self.now).1);
        if today.is_empty() {
            Value::None
        } else {
            rounded(np::sum(today) / 1000.0, 2)
        }
    }
}

/// A forecast and the measurement it is compared with, both per hour.
struct Compared {
    forecast: Option<Series>,
    measured: Option<Series>,
    daylight: bool,
}

/// A number of a stored JSON document (`isinstance(value, (int, float))`).
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        Value::Int(int) => int.to_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        _ => None,
    }
}

fn float_field(value: Option<&Value>) -> Value {
    maybe(value.and_then(number).map(Value::Float))
}

fn int_field(value: Option<&Value>) -> Value {
    #[allow(clippy::cast_possible_truncation)]
    maybe(
        value
            .and_then(number)
            .filter(|number| number.fract() == 0.0)
            .map(|number| Value::from(number as i64)),
    )
}

fn text_field(value: Option<&Value>) -> Value {
    value
        .and_then(Value::as_str_like)
        .map_or(Value::None, Value::from)
}

/// `_pv_learning`: the status of the adaptive PV forecast, if that provider is in use.
fn pv_learning(settings: &Settings, source: &mut dyn Source) -> Value {
    if settings.provider("pvforecast") != Some(ADAPTIVE_PV_PROVIDER) {
        return Value::None;
    }
    let Some(status @ Value::Dict(_)) = &source.learning() else {
        return Value::None;
    };
    let mut factors = Vec::new();
    if let Some(Value::Dict(gains)) = attr(status, "gains") {
        for (key, gain) in gains.iter() {
            let Some(factor) = attr(gain, "gain").and_then(number) else {
                continue;
            };
            let key = key.str();
            let name = settings.plane_names.get(&key).unwrap_or(&key);
            factors.push(object([
                ("name", Value::from(name.as_str())),
                ("gain", rounded(factor, 2)),
                ("days", float_field(attr(gain, "days"))),
                (
                    "curtailed",
                    Value::Bool(attr(gain, "curtailed").is_some_and(truthy)),
                ),
            ]));
        }
    }
    let mut errors: BTreeMap<i64, [Option<f64>; 2]> = BTreeMap::new();
    if let Some(Value::List(metrics)) = attr(status, "metrics") {
        for metric in metrics {
            let (Some(error), Value::Int(lead)) = (
                attr(metric, "mae_w").and_then(number),
                int_field(attr(metric, "horizon_minutes")),
            ) else {
                continue;
            };
            let field = |name| attr(metric, name).and_then(Value::as_str_like);
            let row = errors.entry(lead.as_i64().unwrap_or(0));
            match field("method") {
                _ if field("scope") != Some("plant") => {}
                Some("raw") => row.or_default()[0] = Some(error),
                Some("adaptive") => row.or_default()[1] = Some(error),
                _ => {
                    row.or_default();
                }
            }
        }
    }
    let watts = |error: Option<f64>| maybe(error.map(|w| Value::Float(w.round_ties_even())));
    let leads = errors
        .into_iter()
        .map(|(lead, [raw, adaptive])| {
            object([
                ("lead_minutes", Value::from(lead)),
                ("without_learning_w", watts(raw)),
                ("with_learning_w", watts(adaptive)),
            ])
        })
        .collect();
    object([
        (
            "state",
            attr(status, "state").map_or_else(|| "learning".into(), |v| Value::Str(v.str())),
        ),
        ("message", text_field(attr(status, "message"))),
        ("training_days", float_field(attr(status, "training_days"))),
        (
            "minimum_training_days",
            int_field(attr(status, "minimum_training_days")),
        ),
        (
            "metrics_window_days",
            int_field(attr(status, "metrics_window_days")),
        ),
        ("factors", Value::List(factors)),
        ("leads", Value::List(leads)),
    ])
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Str(text) => !text.is_empty(),
        Value::List(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        other => number(other).is_none_or(|number| number != 0.0),
    }
}

/// `_load`: the usual spread of the load around its forecast.
fn load_band(forecast: &Series, deviation: Option<&Series>) -> Value {
    let Some(deviation) = deviation else {
        return Value::None;
    };
    #[allow(clippy::cast_possible_truncation)]
    let watts = |value: f64| Value::from(value.round_ties_even() as i64);
    let band: Vec<_> = forecast
        .iter()
        .filter_map(|(time, power)| {
            let spread = deviation.at(time)?;
            Some(Value::Tuple(vec![
                millis(time),
                watts(py::max(power - spread, 0.0)),
                watts(power + spread),
            ]))
        })
        .collect();
    if band.is_empty() {
        Value::None
    } else {
        Value::List(band)
    }
}

/// The document of the price model, if it is current and complete.
struct BandDocument {
    hours: Vec<i64>,
    /// The levels in the order of [`PRICE_BAND_LEVELS`], then the point forecast.
    values: Vec<Vec<f64>>,
}

/// `_read_price_band`.
fn read_price_band(settings: &Settings, source: &mut dyn Source, now: i64) -> Option<BandDocument> {
    if settings.provider("elecprice") != Some(PRICE_BAND_PROVIDER) {
        return None;
    }
    let document = match source.price_band() {
        Ok(Some(text)) => eos_coremodel::pyjson::loads(&text)
            .map_err(|_| "not valid JSON".to_owned())
            .and_then(|document| band_document(&document)),
        Ok(None) => Err("no file".to_owned()),
        Err(error) => Err(error.to_string()),
    };
    match document {
        Ok(None) => None,
        Ok(Some((issued, document))) => {
            let complete = document
                .values
                .iter()
                .all(|values| values.len() == document.hours.len());
            (now.saturating_sub(issued) <= PRICE_BAND_MAX_AGE && complete).then_some(document)
        }
        Err(reason) => {
            source.warn(&format!(
                "Prediction overview: price quantiles are not readable ({reason})"
            ));
            None
        }
    }
}

fn band_document(document: &Value) -> Result<Option<(i64, BandDocument)>, String> {
    if !matches!(document, Value::Dict(_)) {
        return Err("not a JSON object".into());
    }
    // No band to show: the model gives a reason and writes no quantiles then.
    if attr(document, "reason").is_some_and(|reason| !matches!(reason, Value::None))
        || attr(document, "provider").and_then(Value::as_str_like) != Some(PRICE_BAND_PROVIDER)
    {
        return Ok(None);
    }
    let time = |value: &Value| {
        value
            .as_str_like()
            .and_then(|text| parse_datetime_in(text, Some("UTC")).ok())
            .and_then(|moment| stamp(&moment).ok())
            .ok_or("invalid time")
    };
    let list = |holder: Option<&Value>, name: &str| match holder.and_then(|h| attr(h, name)) {
        Some(Value::List(items)) if items.len() <= MAX_POINTS => Ok(items.clone()),
        _ => Err(format!("missing {name}")),
    };
    let issued = time(attr(document, "issued_at").unwrap_or(&Value::None))?;
    let hours = list(Some(document), "hours_utc")?
        .iter()
        .map(time)
        .collect::<Result<Vec<_>, _>>()?;
    let mut values = Vec::new();
    for (level, _) in PRICE_BAND_LEVELS {
        values.push(list(attr(document, "quantiles"), level)?);
    }
    values.push(list(Some(document), "point")?);
    let values = values
        .into_iter()
        .map(|items| {
            items
                .iter()
                .map(|value| match value {
                    Value::None => Ok(f64::NAN),
                    value => number(value).ok_or("invalid number"),
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some((issued, BandDocument { hours, values })))
}

/// The estimated prices as gross prices.
struct PriceBand {
    band: Value,
    point: Series,
    estimated_from: Value,
}

/// `_price_band`: gross quantiles per hour and the gross point forecast.
fn price_band(settings: &Settings, window: &mut Window<'_>) -> DataResult<Option<PriceBand>> {
    let Some(document) = read_price_band(settings, window.source, window.now) else {
        return Ok(None);
    };
    // `_gross_factor`: a fee holds until the next one, 0 without a fee provider.
    let fee = window.prediction("elecfee_consumption_amt_kwh")?;
    let percent = window.prediction("elecfee_consumption_percent_amt")?;
    let held = |series: &Option<Series>, time: i64| {
        series.as_ref().map_or(0.0, |series| {
            match series.index.partition_point(|t| *t <= time) {
                0 => 0.0,
                after => series.values[after - 1],
            }
        })
    };
    let mut rows = Vec::new();
    for (i, time) in document.hours.iter().enumerate() {
        let (fee, percent) = (held(&fee, *time), held(&percent, *time));
        let gross: Vec<_> = document
            .values
            .iter()
            .map(|values| {
                let price = (values[i] / 100.0 + fee) * (1.0 + percent / 100.0) * 100.0;
                np::round_digits(price, 2)
            })
            .collect();
        if gross.iter().any(|value| value.is_nan())
            || *time < window.start()
            || *time >= window.end()
        {
            continue;
        }
        rows.push((*time, gross));
    }
    let Some(first) = document.hours.iter().min().filter(|_| !rows.is_empty()) else {
        return Ok(None);
    };
    let band = rows
        .iter()
        .map(|(time, gross)| {
            let mut fields = vec![("time".to_owned(), millis(*time))];
            let names = PRICE_BAND_LEVELS.iter().map(|(_, field)| *field);
            for (name, value) in names.chain(["point"]).zip(gross) {
                fields.push((name.to_owned(), Value::Float(*value)));
            }
            Value::Dict(Dict::from_str_pairs(fields))
        })
        .collect();
    let (index, values) = rows
        .iter()
        .map(|(time, gross)| (*time, gross.last().copied().unwrap_or(f64::NAN)))
        .unzip();
    Ok(Some(PriceBand {
        band: Value::List(band),
        point: Series { index, values },
        estimated_from: millis(*first),
    }))
}

/// `_price_days`: lowest, highest and mean hourly price of each day from today on.
fn price_days(window: &Window<'_>, hourly: &Series) -> Value {
    let mut rows = Vec::new();
    let last = hourly.index.iter().copied().max().unwrap_or(i64::MIN);
    for offset in 0..window.last_day() {
        let (first, end) = (window.day(offset), window.day(offset + 1));
        if first > last {
            break;
        }
        let part: Vec<_> = hourly
            .iter()
            .filter(|(time, _)| (first..end).contains(time))
            .collect();
        let Some(&start) = part.first() else {
            continue;
        };
        let (mut low, mut high) = (start, start);
        for &(time, value) in &part {
            if value < low.1 {
                low = (time, value);
            }
            if value > high.1 {
                high = (time, value);
            }
        }
        let values: Vec<_> = part.iter().map(|(_, value)| *value).collect();
        rows.push(object([
            ("day", millis(first)),
            ("lowest", rounded(low.1, 2)),
            ("lowest_at", millis(low.0)),
            ("highest", rounded(high.1, 2)),
            ("highest_at", millis(high.0)),
            ("mean", rounded(np::mean(&values), 2)),
        ]));
    }
    Value::List(rows)
}

fn price(settings: &Settings, window: &mut Window<'_>) -> DataResult<Value> {
    let Some(price) = window.prediction("elecprice_marketprice_kwh")? else {
        return Ok(Value::None);
    };
    let price = price.scaled(100.0);
    let estimate = price_band(settings, window)?;
    let end = price.last().map_or(i64::MAX, |(time, _)| time);
    let beyond = estimate.as_ref().and_then(|estimate| {
        Series::from_pairs(estimate.point.iter().filter(|(time, _)| *time > end))
    });
    let mut combined = price.mean(HOUR, window.start())?;
    if let Some(beyond) = &beyond {
        combined.index.extend(&beyond.index);
        combined.values.extend(&beyond.values);
    }
    let step = median_step(&price.index).unwrap_or(HOUR);
    let past = price.index.partition_point(|time| *time <= window.now);
    let current = past
        .checked_sub(1)
        .filter(|i| window.now - price.index[*i] < step)
        .map(|i| rounded(price.values[i], 2));
    let feed_in = window.prediction("feed_in_tariff_kwh")?;
    let fee = window.prediction("elecfee_consumption_amt_kwh")?;
    let (band, estimated_from) = estimate.map_or((Value::None, Value::None), |estimate| {
        (estimate.band, estimate.estimated_from)
    });
    Ok(object([
        ("unit", "ct/kWh".into()),
        ("price", price.points(2, 1.0)),
        ("now", maybe(current)),
        ("feed_in", points(feed_in.as_ref(), 2, 100.0)),
        ("grid_fee", points(fee.as_ref(), 2, 100.0)),
        ("band", band),
        ("estimated_from", estimated_from),
        ("estimate_beyond_horizon", points(beyond.as_ref(), 2, 1.0)),
        ("daily", price_days(window, &combined)),
    ]))
}

impl Slots {
    /// `_plan_frame`: sorted by time.
    fn sorted(&self) -> Self {
        let mut order: Vec<_> = (0..self.index.len()).collect();
        order.sort_by_key(|i| self.index[*i]);
        let columns = self
            .columns
            .iter()
            .filter(|(_, values)| values.len() == self.index.len())
            .map(|(name, values)| (name.clone(), order.iter().map(|i| values[*i]).collect()))
            .collect();
        Self {
            index: order.iter().map(|i| self.index[*i]).collect(),
            columns,
        }
    }

    /// The values of a column before `end` that are not missing.
    fn series(&self, name: &str, end: i64) -> Option<Series> {
        let values = self.columns.get(name)?;
        let (index, values) = self
            .index
            .iter()
            .copied()
            .zip(values.iter().copied())
            .filter(|(time, value)| *time < end && !value.is_nan())
            .unzip();
        Some(Series { index, values })
    }

    /// `_slot`: 15 minutes for a plan of one slot.
    fn step(&self) -> i64 {
        median_step(&self.index).unwrap_or(SAMPLE_INTERVAL)
    }

    /// `_mode_of`: the operation mode of a battery in each slot.
    fn modes(&self, battery: &str) -> Vec<&'static str> {
        let columns: Vec<_> = MODES
            .iter()
            .filter_map(|mode| {
                let column = self.columns.get(&format!("{battery}_{mode}_op_mode"))?;
                Some((*mode, column))
            })
            .collect();
        (0..self.index.len())
            .map(|i| {
                columns
                    .iter()
                    .find(|(_, column)| column[i] == 1.0)
                    .map_or(DEFAULT_MODE, |(mode, _)| *mode)
            })
            .collect()
    }
}

/// `_battery`: the batteries and the plan they follow, and whether a plan is shown.
fn battery(
    settings: &Settings,
    window: &mut Window<'_>,
    plan: Option<&Plan>,
) -> DataResult<Option<(Value, bool)>> {
    let slots = plan.map(|plan| plan.solution.sorted());
    let end = window.end();
    let mut batteries = Vec::new();
    for battery in &settings.batteries {
        let measured = window.sampled(Some(&battery.soc_key))?;
        let planned = slots.as_ref().and_then(|slots| {
            let soc = slots.series(&format!("{}_soc_factor", battery.id), end)?;
            Some((slots, soc))
        });
        if measured.is_none() && planned.is_none() {
            continue;
        }
        let (mut modes, mut from, mut until) = (Value::None, Value::None, Value::None);
        if let Some((slots, _)) = &planned {
            let named: Vec<_> = slots
                .index
                .iter()
                .copied()
                .zip(slots.modes(&battery.id))
                .filter(|(time, _)| *time < end)
                .collect();
            let charging = |slot: &&(i64, &str)| slot.1 == "forced_charge";
            if let (Some((first, _)), Some((last, _))) =
                (named.iter().find(charging), named.iter().rfind(charging))
            {
                from = millis(*first);
                until = millis(last + slots.step());
            }
            modes = Value::List(
                named
                    .into_iter()
                    .map(|(time, mode)| Value::Tuple(vec![millis(time), mode.into()]))
                    .collect(),
            );
        }
        let measured = measured.map(|series| series.scaled(100.0));
        batteries.push(object([
            ("battery_id", Value::from(battery.id.as_str())),
            ("measured", points(measured.as_ref(), 1, 1.0)),
            (
                "planned",
                points(
                    planned.as_ref().map(|(_, soc)| soc.scaled(100.0)).as_ref(),
                    1,
                    1.0,
                ),
            ),
            ("modes", modes),
            (
                "current",
                maybe(
                    measured
                        .as_ref()
                        .and_then(Series::last)
                        .map(|(_, soc)| rounded(soc, 1)),
                ),
            ),
            ("min_soc", maybe(battery.min_soc.map(Value::Float))),
            ("max_soc", maybe(battery.max_soc.map(Value::Float))),
            ("grid_charge_from", from),
            ("grid_charge_until", until),
        ]));
    }
    if batteries.is_empty() {
        return Ok(None);
    }
    let figures = plan
        .zip(slots.as_ref())
        .filter(|(_, slots)| !slots.index.is_empty())
        .map(|(plan, slots)| {
            let step = slots.step();
            let imported = slots.columns.get("grid_consumption_energy_wh").map(|wh| {
                let wh: Vec<_> = wh
                    .iter()
                    .map(|wh| if wh.is_nan() { 0.0 } else { *wh })
                    .collect();
                rounded(np::sum(&wh) / 1000.0, 2)
            });
            let count = i64::try_from(slots.index.len()).unwrap_or(i64::MAX);
            #[allow(clippy::cast_precision_loss)]
            let hours = count.saturating_mul(step) as f64 / HOUR as f64;
            object([
                ("generated_at", millis(plan.generated_at)),
                ("slot_seconds", Value::from(step / NS)),
                ("horizon_hours", rounded(hours, 2)),
                ("grid_import_kwh", maybe(imported)),
                ("total_costs_amt", rounded(plan.total_costs, 2)),
            ])
        });
    let planned = figures.is_some();
    Ok(Some((
        object([
            ("batteries", Value::List(batteries)),
            ("plan", maybe(figures)),
        ]),
        planned,
    )))
}

/// `_absence`: one entry of the summary of the absence store.
fn absence(data: Option<&Value>) -> Result<Value, &'static str> {
    let Some(data @ Value::Dict(_)) = data else {
        return Ok(Value::None);
    };
    let time = |name: &str| match attr(data, name).filter(|value| truthy(value)) {
        None => Ok(Value::None),
        Some(value) => value
            .as_str_like()
            .and_then(|text| parse_datetime_in(text, None).ok())
            .and_then(|moment| instant_ms(&moment))
            .ok_or("invalid time"),
    };
    let start = time("start")?;
    if matches!(start, Value::None) {
        return Err("missing start");
    }
    let zones = match attr(data, "zone_ids") {
        Some(Value::List(zones) | Value::Tuple(zones)) => zones.clone(),
        _ => Vec::new(),
    };
    Ok(object([
        (
            "id",
            Value::Str(attr(data, "id").ok_or("missing id")?.str()),
        ),
        ("label", text_field(attr(data, "label"))),
        ("start", start),
        ("end", time("end")?),
        ("zone_ids", Value::List(zones)),
    ]))
}

/// `_absences`: the running and the next stored absence while the presence forecast is used.
fn absences(settings: &Settings, source: &mut dyn Source) -> Value {
    // The planner ignores stored absences without the provider.
    if settings.provider("presence") != Some(PRESENCE_PROVIDER) {
        return Value::None;
    }
    let Some(summary) = source.absences() else {
        return Value::None;
    };
    let entries = absence(attr(&summary, "active"))
        .and_then(|active| Ok((active, absence(attr(&summary, "next"))?)));
    match entries {
        Ok((active, next)) => object([("active", active), ("next", next)]),
        Err(reason) => {
            source.warn(&format!(
                "Prediction overview: stored absences are not readable ({reason})"
            ));
            Value::None
        }
    }
}

/// `_heat`, and whether a zone is planned.
fn heat(
    settings: &Settings,
    window: &mut Window<'_>,
    plan: Option<&Plan>,
) -> DataResult<Option<(Value, bool)>> {
    if settings.heat_sources.is_empty() {
        return Ok(None);
    }
    let slots = plan.map(|plan| plan.prediction.sorted());
    let end = window.end();
    let mut zones = Vec::new();
    for heat in plan.map_or(&[][..], |plan| &plan.heat) {
        let zone = settings.zones.iter().find(|zone| zone.id == heat.zone_id);
        let source_id = heat.plan_id.split('@').next().unwrap_or_default();
        let power_key = settings
            .heat_sources
            .iter()
            .find(|(id, _)| id == source_id)
            .and_then(|(_, key)| key.as_deref());
        let area = zone
            .and_then(|zone| zone.presence_area.as_deref())
            .filter(|area| !area.is_empty())
            .unwrap_or(&heat.zone_id);
        let presence = window.prediction(&format!("presence_probability_{area}"))?;
        let planned = slots
            .as_ref()
            .and_then(|slots| slots.series(&format!("{source_id}_planned_electric_w"), end));
        let shown = || {
            heat.intervals
                .iter()
                .filter(|interval| interval.start < end)
        };
        let defrost: Vec<_> = shown()
            .filter_map(|interval| {
                let probability = interval.defrost_probability?;
                let extra = interval.defrost_extra_w.unwrap_or(0.0).round_ties_even();
                Some(Value::Tuple(vec![
                    millis(interval.start),
                    rounded(probability * 100.0, 1),
                    Value::Float(extra),
                ]))
            })
            .collect();
        let target = shown()
            .map(|interval| {
                Value::Tuple(vec![millis(interval.start), rounded(interval.target_c, 2)])
            })
            .collect();
        let room = window.sampled(zone.and_then(|zone| zone.room_key.as_deref()))?;
        let power = window.sampled(power_key)?;
        zones.push(object([
            ("zone_id", Value::from(heat.zone_id.as_str())),
            ("source_id", Value::from(source_id)),
            ("room_measured", points(room.as_ref(), 2, 1.0)),
            ("room_target", Value::List(target)),
            ("power_planned", points(planned.as_ref(), 0, 1.0)),
            ("power_measured", points(power.as_ref(), 0, 1.0)),
            ("presence", points(presence.as_ref(), 0, 100.0)),
            (
                "defrost",
                if defrost.is_empty() {
                    Value::None
                } else {
                    Value::List(defrost)
                },
            ),
        ]));
    }
    let planned = !zones.is_empty();
    let absences = absences(settings, window.source);
    Ok(Some((
        object([("zones", Value::List(zones)), ("absences", absences)]),
        planned,
    )))
}

fn note(section: &str, code: &str, message: Option<&str>) -> Value {
    object([
        ("section", section.into()),
        ("code", code.into()),
        ("message", message.map_or(Value::None, Value::from)),
    ])
}

/// `_days`: how far the forecasts were off per past day, and today so far.
fn days(window: &Window<'_>, series: &[Compared; 4]) -> Vec<Value> {
    let first = i64::try_from(window.first_day).unwrap_or(0);
    let mut rows = Vec::new();
    for offset in -first..1 {
        let (start, end) = (window.day(offset), window.day(offset + 1));
        let [pv, raw, load, temperature] = series
            .each_ref()
            .map(|series| window.compare(series, start, end));
        if pv.is_none() && raw.is_none() && load.is_none() && temperature.is_none() {
            continue;
        }
        let energy = |pairs: Option<Pairs>| maybe(pairs.map(|pairs| pairs.energy()));
        rows.push(object([
            ("day", millis(start)),
            ("pv", energy(pv)),
            ("pv_without_learning", energy(raw)),
            ("load", energy(load)),
            (
                "temperature",
                maybe(temperature.map(|pairs| pairs.temperature())),
            ),
        ]));
    }
    rows
}

/// `build_prediction_overview(past_days, future_days)` at `now` with the latest optimization,
/// if one has run, as the dump of a `PredictionOverview`.
///
/// # Errors
/// Storage errors, and `NotSupported` for more data than an answer can hold.
pub fn build(
    settings: &Settings,
    now: &DateTime,
    past_days: usize,
    future_days: usize,
    source: &mut dyn Source,
    plan: Option<&Plan>,
) -> DataResult<Value> {
    let local = now.in_timezone(&TzArg::Name(settings.timezone.clone()))?;
    let noon = start_of_day(&local)?.add(&Units {
        hours: Num::Int(12),
        ..Units::default()
    })?;
    // Today and the days after it.
    let last_day = i64::try_from(future_days).unwrap_or(1) + 1;
    let first_day = i64::try_from(past_days).unwrap_or(1);
    let days_of = (-first_day..=last_day)
        .map(|offset| {
            let day = noon.add(&Units {
                days: Num::Int(offset),
                ..Units::default()
            })?;
            stamp(&start_of_day(&day)?)
        })
        .collect::<DataResult<Vec<_>>>()?;
    let moment = |ns: Option<&i64>| datetime_utc(floor(ns.copied().unwrap_or(0), 1000));
    let bounds = (moment(days_of.first())?, moment(days_of.last())?);
    let window = &mut Window {
        now: stamp(&local)?,
        days: days_of,
        first_day: past_days,
        bounds,
        source,
        measured: HashMap::new(),
        budget: MAX_POINTS,
    };

    let pv_forecast = window.prediction("pvforecast_ac_power")?;
    let pv_raw = window.prediction("pvforecast_adaptive_raw_ac_power")?;
    let pv_measured = window.meter_power(&settings.pv_meters)?;
    let load_forecast = window.prediction("loadforecast_power_w")?;
    let load_measured = window.meter_power(&settings.load_meters)?;
    let temperature = window.prediction("weather_temp_air")?;
    let outdoor_key = settings
        .zones
        .iter()
        .find_map(|zone| zone.outdoor_key.as_deref().filter(|key| !key.is_empty()));
    let outdoor = window.measurement(outdoor_key)?;
    let outdoor = window.hourly(outdoor.as_ref())?;
    let clouds = window.prediction("weather_total_clouds")?;
    let irradiation = window.prediction("weather_ghi")?;

    let compared = [
        Compared {
            forecast: window.hourly(pv_forecast.as_ref())?,
            measured: pv_measured.clone(),
            daylight: true,
        },
        Compared {
            forecast: window.hourly(pv_raw.as_ref())?,
            measured: pv_measured.clone(),
            daylight: true,
        },
        Compared {
            forecast: window.hourly(load_forecast.as_ref())?,
            measured: load_measured.clone(),
            daylight: false,
        },
        Compared {
            forecast: window.hourly(temperature.as_ref())?,
            measured: outdoor.clone(),
            daylight: false,
        },
    ];
    let [pv_pairs, raw_pairs, load_pairs, temperature_pairs] = &compared;

    let weather = if temperature.is_none() && clouds.is_none() && irradiation.is_none() {
        Value::None
    } else {
        object([
            ("temperature_forecast", points(temperature.as_ref(), 1, 1.0)),
            ("temperature_measured", points(outdoor.as_ref(), 1, 1.0)),
            ("clouds", points(clouds.as_ref(), 1, 1.0)),
            ("irradiation", points(irradiation.as_ref(), 1, 1.0)),
            ("accuracy", window.accuracy(temperature_pairs)),
        ])
    };
    let pv = pv_forecast.as_ref().map_or(Value::None, |forecast| {
        object([
            ("forecast", forecast.points(1, 1.0)),
            ("forecast_without_learning", points(pv_raw.as_ref(), 1, 1.0)),
            ("measured", points(pv_measured.as_ref(), 1, 1.0)),
            (
                "daily",
                window.daily_energy(pv_pairs.forecast.as_ref(), raw_pairs.forecast.as_ref()),
            ),
            (
                "measured_today_kwh",
                window.measured_today(pv_measured.as_ref()),
            ),
            ("accuracy", window.accuracy(pv_pairs)),
            ("accuracy_without_learning", window.accuracy(raw_pairs)),
            ("learning", pv_learning(settings, window.source)),
        ])
    });
    let load = match &load_forecast {
        None => Value::None,
        Some(forecast) => {
            let deviation = window.prediction("loadakkudoktor_std_power_w")?;
            object([
                ("forecast", forecast.points(1, 1.0)),
                ("band", load_band(forecast, deviation.as_ref())),
                ("measured", points(load_measured.as_ref(), 1, 1.0)),
                (
                    "daily",
                    window.daily_energy(load_pairs.forecast.as_ref(), None),
                ),
                (
                    "measured_today_kwh",
                    window.measured_today(load_measured.as_ref()),
                ),
                ("accuracy", window.accuracy(load_pairs)),
            ])
        }
    };
    let price = price(settings, window)?;
    let battery = battery(settings, window, plan)?;
    let heat = heat(settings, window, plan)?;
    let days = days(window, &compared);

    // `_notes`: the reasons for what the answer lacks.
    let mut notes = Vec::new();
    let missing = |section: &str, prediction: &str| {
        let configured = settings.provider(prediction).is_some();
        note(
            section,
            if configured {
                "no_data"
            } else {
                "not_configured"
            },
            None,
        )
    };
    for (section, prediction, part) in [
        ("pv", "pvforecast", &pv),
        ("load", "load", &load),
        ("price", "elecprice", &price),
    ] {
        if matches!(part, Value::None) {
            notes.push(missing(section, prediction));
        }
    }
    match &battery {
        None if settings.batteries.is_empty() => {
            notes.push(note("battery", "not_configured", None));
        }
        None | Some((_, false)) => notes.push(note("battery", "no_plan", None)),
        Some(_) => {}
    }
    if matches!(weather, Value::None) {
        notes.push(missing("weather", "weather"));
    }
    match &heat {
        None => notes.push(note("heat", "not_configured", None)),
        Some((_, planned)) => {
            let warnings = plan.map_or(&[][..], |plan| &plan.warnings);
            let before = notes.len();
            for (code, message) in warnings {
                if code.starts_with("thermal_") {
                    let message = Some(message.as_str()).filter(|text| !text.is_empty());
                    notes.push(note("heat", code, message));
                }
            }
            if !planned && notes.len() == before {
                notes.push(note("heat", "no_plan", None));
            }
        }
    }
    let meters = |keys: &[String]| {
        if keys.is_empty() {
            "measurement_not_configured"
        } else {
            "no_measurements"
        }
    };
    if pv_forecast.is_some() && pv_measured.is_none() {
        notes.push(note("pv", meters(&settings.pv_meters), None));
    }
    if load_forecast.is_some() && load_measured.is_none() {
        notes.push(note("load", meters(&settings.load_meters), None));
    }
    if days.is_empty() {
        let keys = if settings.pv_meters.is_empty() {
            &settings.load_meters
        } else {
            &settings.pv_meters
        };
        notes.push(note("days", meters(keys), None));
    }

    let part = |section: Option<(Value, bool)>| maybe(section.map(|(value, _)| value));
    Ok(object([
        ("generated_at", millis(window.now)),
        ("timezone", Value::from(settings.timezone.as_str())),
        ("start", millis(window.start())),
        ("end", millis(window.end())),
        ("today", millis(window.day(0))),
        ("pv", pv),
        ("load", load),
        ("price", price),
        ("battery", part(battery)),
        ("weather", weather),
        ("heat", part(heat)),
        ("days", Value::List(days)),
        ("notes", Value::List(notes)),
    ]))
}
