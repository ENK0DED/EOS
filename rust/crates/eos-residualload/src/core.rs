//! The numerical core of the residual-load price model.
//!
//! Port of `akkudoktoreos/prediction/elecpriceresidualloadcore.py`. Gradient boosting
//! (eos-gbm) estimates load, onshore and offshore wind and solar generation from the
//! weather forecasts of 12 locations, retrained monthly (Stage A); a monotonic price
//! curve of the residual load, trained weekly on the eight weeks before, turns it into a
//! price anchored to the known price of the next day (Stage B), with an upper branch above
//! the knee of the residual load (`TailCurve`) and a correction by the recent load error.
//!
//! pandas objects are plain vectors here ([`Series`], [`Frame`]); instants are
//! nanoseconds in UTC, days ordinals ([`Day`]). See `rust/PORTING.md`, section
//! `eos-residualload`, for what differs from the reference.

use std::collections::{BTreeMap, HashMap, HashSet};

use eos_gbm::{HistGradientBoostingRegressor, MonotonicConstraint, Params};
use eos_numeric::{NdArray, np};

use crate::cal::{self, Day, HOUR, Ns};
use crate::error::{Error, Result};
use crate::frame::{Frame, Series, intersection, reindex};
use crate::npx;

/// `ISSUE_HOUR_LOCAL`.
pub const ISSUE_HOUR_LOCAL: i64 = 13;
/// `TARGET_DAYS`.
pub const TARGET_DAYS: [i64; 4] = [2, 3, 4, 5];
/// `WEATHER_LEADS`.
pub const WEATHER_LEADS: [i64; 4] = [3, 4, 5, 6];
/// `WEATHER_VARS`.
pub const WEATHER_VARS: [&str; 5] = [
    "wind_speed_100m",
    "wind_speed_10m",
    "shortwave_radiation",
    "temperature_2m",
    "cloud_cover",
];
/// `WEATHER_PUBLISH_DELAY_H`.
pub const WEATHER_PUBLISH_DELAY_H: i64 = 12;
/// `MEASUREMENT_DELAY_H`.
pub const MEASUREMENT_DELAY_H: i64 = 12;
/// `STAGE_A_TARGETS`: the columns of the measurements, in this order.
pub const STAGE_A_TARGETS: [&str; 4] = ["load_mw", "wind_on_mw", "wind_off_mw", "pv_mw"];
/// `WEATHER_POINTS`: (id, latitude, longitude) in the trained feature order.
pub const WEATHER_POINTS: [(&str, f64, f64); 12] = [
    ("won_husum", 54.50, 9.05),
    ("won_hannover", 52.40, 9.70),
    ("won_uckermark", 53.10, 13.80),
    ("won_boerde", 52.10, 11.60),
    ("woff_borkum", 54.00, 6.50),
    ("woff_baltic", 54.60, 12.65),
    ("pv_muenchen", 48.10, 11.60),
    ("pv_wuerzburg", 49.80, 9.95),
    ("pv_stuttgart", 48.80, 9.20),
    ("pv_cottbus", 51.75, 14.30),
    ("last_berlin", 52.50, 13.40),
    ("last_ruhr", 51.45, 7.00),
];
/// The number of weather columns (`len(weather_columns())`).
pub const WEATHER_WIDTH: usize = WEATHER_POINTS.len() * WEATHER_VARS.len();
/// `BASIS_VERSION`.
pub const BASIS_VERSION: &str = "pv_nonnegative_u3_tail_load_error_normal_anchor_v3";
/// `LEVEL_QUANTILE`.
pub const LEVEL_QUANTILE: f64 = 0.95;
/// `LEVEL_WINDOW_H`.
pub const LEVEL_WINDOW_H: usize = 365 * 24;
/// `LEVEL_MIN_H`.
pub const LEVEL_MIN_H: usize = 60 * 24;
/// `LEVEL_LAG_H`.
pub const LEVEL_LAG_H: usize = 48;
/// `MIN_TRAIN_ROWS`.
pub const MIN_TRAIN_ROWS: usize = 1500;
/// `CURVE_WEEKS`.
pub const CURVE_WEEKS: i64 = 8;
/// `MIN_CURVE_ROWS`.
pub const MIN_CURVE_ROWS: usize = 500;
/// `WINDOW_DAYS`: the lookback of the error history.
pub const WINDOW_DAYS: i64 = 120;
/// `MIN_DAYS`.
pub const MIN_DAYS: usize = 40;
/// `QUANTILES`.
pub const QUANTILES: [f64; 5] = [0.10, 0.25, 0.50, 0.75, 0.90];
/// `LEVEL_DAYS`.
pub const LEVEL_DAYS: i64 = 28;
/// `LEVEL_MIN_DAYS`.
pub const LEVEL_MIN_DAYS: usize = 20;
/// `LEVEL_FLOOR` in ct/kWh.
pub const LEVEL_FLOOR: f64 = 2.0;
/// `SCALE_CLIP`.
pub const SCALE_CLIP: (f64, f64) = (0.5, 2.5);
/// `CURVE_TAIL_KNEE_QUANTILE`.
pub const CURVE_TAIL_KNEE_QUANTILE: Option<f64> = Some(0.985);
/// `CURVE_TAIL_BASE_QUANTILE`.
pub const CURVE_TAIL_BASE_QUANTILE: f64 = 0.95;
/// `CURVE_TAIL_GROWTH_MAX` in 1/GW.
pub const CURVE_TAIL_GROWTH_MAX: f64 = 0.15;
/// `TAIL_MIN_ROWS`.
pub const TAIL_MIN_ROWS: usize = 50;
/// `TAIL_MIN_BASE_ROWS`.
pub const TAIL_MIN_BASE_ROWS: usize = 10;
/// `ANCHOR_NORMAL_QUANTILE`.
pub const ANCHOR_NORMAL_QUANTILE: Option<f64> = Some(0.95);
/// `ANCHOR_NORMAL_MIN_HOURS`.
pub const ANCHOR_NORMAL_MIN_HOURS: usize = 6;
/// `LOAD_ERROR_WEIGHT`: the weight of the load error per target day.
pub const LOAD_ERROR_WEIGHT: [(i64, f64); 5] =
    [(1, 0.6), (2, 0.55), (3, 0.45), (4, 0.35), (5, 0.3)];
/// `LOAD_ERROR_MIN_HOURS`.
pub const LOAD_ERROR_MIN_HOURS: usize = 20;
/// `LOAD_ERROR_MAX_AGE_H`.
pub const LOAD_ERROR_MAX_AGE_H: i64 = 48;
/// `LOAD_ERROR_LIMIT_MW`.
pub const LOAD_ERROR_LIMIT_MW: f64 = 6000.0;

/// `DAMPING[n]`.
#[must_use]
pub fn damping(n: i64) -> Option<f64> {
    match n {
        2 => Some(0.8),
        3 => Some(0.6),
        4 => Some(0.5),
        5 => Some(0.4),
        _ => None,
    }
}

/// `GBM_PARAMS` of `_gbm`.
#[must_use]
pub fn gbm_params() -> Params {
    Params {
        max_iter: 250,
        learning_rate: 0.06,
        max_leaf_nodes: 31,
        min_samples_leaf: 50,
        l2_regularization: 1.0,
        monotonic_cst: None,
        random_state: 0,
    }
}

/// `CURVE_PARAMS` with `monotonic_cst=[1, 0, 0]` of `PriceCurve.curve`.
#[must_use]
pub fn curve_params() -> Params {
    Params {
        max_iter: 100,
        learning_rate: 0.1,
        max_leaf_nodes: 8,
        min_samples_leaf: 20,
        l2_regularization: 1.0,
        monotonic_cst: Some(vec![
            MonotonicConstraint::Pos,
            MonotonicConstraint::NoCst,
            MonotonicConstraint::NoCst,
        ]),
        random_state: 0,
    }
}

/// `weather_columns()`: `<location>__<variable>` in the model's feature order.
#[must_use]
pub fn weather_columns() -> Vec<String> {
    WEATHER_POINTS
        .iter()
        .flat_map(|(id, _, _)| WEATHER_VARS.iter().map(move |v| format!("{id}__{v}")))
        .collect()
}

// ------------------------------------------------------------------ market calendar

/// `local_midnight_utc(day)`: the start of a market day.
#[must_use]
pub fn local_midnight_utc(day: Day) -> Ns {
    cal::from_local(day, 0)
}

/// `local_day_hours(day)`: the UTC hours of a market day, 23, 24 or 25.
#[must_use]
pub fn local_day_hours(day: Day) -> Vec<Ns> {
    let start = local_midnight_utc(day);
    let end = local_midnight_utc(day.plus_days(1));
    let mut hours = Vec::new();
    let mut t = start;
    while t < end {
        hours.push(t);
        t = t.saturating_add(HOUR);
    }
    hours
}

/// `issue_time(day)`: 13:00 local of a day.
#[must_use]
pub fn issue_time(day: Day) -> Ns {
    cal::from_local(day, ISSUE_HOUR_LOCAL)
}

/// `price_available_at(hours)`: 13:00 local of the day before the local day of each hour.
#[must_use]
pub fn price_available_at(hours: &[Ns]) -> Vec<Ns> {
    hours
        .iter()
        .map(|&t| cal::from_local(cal::local_day(t).plus_days(-1), ISSUE_HOUR_LOCAL))
        .collect()
}

/// `measurement_available_at(hours)`: 12 hours after the end of the local day of each
/// hour.
#[must_use]
pub fn measurement_available_at(hours: &[Ns]) -> Vec<Ns> {
    hours
        .iter()
        .map(|&t| {
            cal::from_local(cal::local_day(t).plus_days(1), 0)
                .saturating_add(MEASUREMENT_DELAY_H * HOUR)
        })
        .collect()
}

/// `weather_lead(n)`: 3 for D+1, else `n + 1`.
#[must_use]
pub fn weather_lead(n: i64) -> i64 {
    if n == 1 { 3 } else { n + 1 }
}

/// `weather_available_at(hours, lead_k)`: `24 * K` hours before, plus the publication
/// delay.
#[must_use]
pub fn weather_available_at(hours: &[Ns], lead_k: i64) -> Vec<Ns> {
    hours
        .iter()
        .map(|&t| t.saturating_sub((24 * lead_k - WEATHER_PUBLISH_DELAY_H) * HOUR))
        .collect()
}

/// `month_start(day)`.
#[must_use]
pub fn month_start(day: Day) -> Day {
    day.first_of_month()
}

/// `week_start(day)`: the Monday of the week.
#[must_use]
pub fn week_start(day: Day) -> Day {
    day.plus_days(-day.weekday())
}

// ------------------------------------------------------------------ inputs

/// The frames of the weather per lead day `K`, in the order of `WEATHER_LEADS` or of the
/// caller (a `dict[int, DataFrame]`); each frame has the columns of [`weather_columns`].
pub type Weather = Vec<(i64, Frame)>;

/// The frame of a lead day.
fn lead_frame(weather: &Weather, k: i64) -> Result<&Frame> {
    weather
        .iter()
        .find(|(lead, _)| *lead == k)
        .map(|(_, frame)| frame)
        .ok_or_else(|| Error::key(k.to_string()))
}

/// `Inputs`: the raw inputs indexed by UTC hour.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inputs {
    /// Hourly day-ahead prices in ct/kWh.
    pub price: Series,
    /// Measurements in MW, the columns of [`STAGE_A_TARGETS`].
    pub meas: Frame,
    /// The weather per lead day.
    pub weather: Weather,
}

/// `Knowledge`: the data available at the issue instant of a day.
#[derive(Debug, Clone, PartialEq)]
pub struct Knowledge {
    /// The issue day D.
    pub day: Day,
    /// 13:00 local of D.
    pub issue_utc: Ns,
    /// The prices known by then.
    pub price: Series,
    /// The measurements known by then.
    pub meas: Frame,
    /// The weather runs published by then.
    pub weather: Weather,
    /// The publication instants of the known prices.
    pub price_avail: Vec<Ns>,
    /// The publication instants of the known measurements.
    pub meas_avail: Vec<Ns>,
}

impl Knowledge {
    /// `target_hours(n)`: the hours of D+n.
    #[must_use]
    pub fn target_hours(&self, n: i64) -> Vec<Ns> {
        local_day_hours(self.day.plus_days(n))
    }

    /// `all_target_hours()`: the hours of D+2 to D+5.
    #[must_use]
    pub fn all_target_hours(&self) -> Vec<Ns> {
        TARGET_DAYS
            .iter()
            .flat_map(|&n| self.target_hours(n))
            .collect()
    }
}

/// `build_knowledge(inputs, day)`: the inputs available at 13:00 local of the day.
///
/// The checks of the reference against a leak (`LeakError`) cannot fail: they compute the
/// same instants again.
#[must_use]
pub fn build_knowledge(inputs: &Inputs, day: Day) -> Knowledge {
    let issue = issue_time(day);
    let pa = price_available_at(&inputs.price.index);
    let ma = measurement_available_at(&inputs.meas.index);
    let pm: Vec<bool> = pa.iter().map(|&t| t <= issue).collect();
    let mm: Vec<bool> = ma.iter().map(|&t| t <= issue).collect();
    let weather = inputs
        .weather
        .iter()
        .map(|(k, w)| {
            let keep: Vec<bool> = weather_available_at(&w.index, *k)
                .iter()
                .map(|&t| t <= issue)
                .collect();
            (*k, w.filter(&keep))
        })
        .collect();
    Knowledge {
        day,
        issue_utc: issue,
        price: inputs.price.filter(&pm),
        meas: inputs.meas.filter(&mm),
        weather,
        price_avail: pa
            .iter()
            .zip(&pm)
            .filter(|(_, k)| **k)
            .map(|(&t, _)| t)
            .collect(),
        meas_avail: ma
            .iter()
            .zip(&mm)
            .filter(|(_, k)| **k)
            .map(|(&t, _)| t)
            .collect(),
    }
}

// ------------------------------------------------------------------ calendar features

/// `_easter(year)`: Easter Sunday (the anonymous Gregorian algorithm).
///
/// # Errors
///
/// `ValueError` for a year outside 1 to 9999.
pub fn easter(year: i64) -> Result<Day> {
    if !(1..=9999).contains(&year) {
        return Err(Error::value("year out of range"));
    }
    let (a, b, c) = (year % 19, year / 100, year % 100);
    let (d, e) = (b / 4, b % 4);
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let (i, k) = (c / 4, c % 4);
    let el = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + el * 22) / 451;
    let total = h + el - 7 * m + 114;
    let (month, day) = (total / 31, total % 31);
    let month = u32::try_from(month).map_err(|_| Error::value("month out of range"))?;
    let day = u32::try_from(day + 1).map_err(|_| Error::value("day out of range"))?;
    Day::from_ymd(year, month, day)
}

/// `german_holidays(year)`: the national holidays.
///
/// # Errors
///
/// `ValueError` for a year outside 1 to 9999.
pub fn german_holidays(year: i64) -> Result<HashSet<Day>> {
    let e = easter(year)?;
    Ok([
        Day::from_ymd(year, 1, 1)?,
        e.plus_days(-2),
        e.plus_days(1),
        Day::from_ymd(year, 5, 1)?,
        e.plus_days(39),
        e.plus_days(50),
        Day::from_ymd(year, 10, 3)?,
        Day::from_ymd(year, 12, 25)?,
        Day::from_ymd(year, 12, 26)?,
    ]
    .into_iter()
    .collect())
}

/// `calendar_features(idx)`: local hour, weekday, holiday and season of each instant.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Calendar {
    /// `hour`: the local hour.
    pub hour: Vec<i64>,
    /// `dow`: the local weekday, Monday 0.
    pub dow: Vec<i64>,
    /// `holiday`: 1.0 on a German holiday, else 0.0.
    pub holiday: Vec<f64>,
    /// `doy_sin`: `sin(2 pi doy / 365.25)`.
    pub doy_sin: Vec<f64>,
    /// `doy_cos`: `cos(2 pi doy / 365.25)`.
    pub doy_cos: Vec<f64>,
}

/// `calendar_features(idx)`.
#[must_use]
pub fn calendar_features(idx: &[Ns]) -> Calendar {
    let mut holidays: HashMap<i64, HashSet<Day>> = HashMap::new();
    let mut out = Calendar::default();
    let two_pi = 2.0 * std::f64::consts::PI;
    for &t in idx {
        let day = cal::local_day(t);
        let year = day.ymd().0;
        let set = holidays
            .entry(year)
            .or_insert_with(|| german_holidays(year).unwrap_or_default());
        out.hour.push(cal::local_hour(t));
        out.dow.push(day.weekday());
        out.holiday.push(if set.contains(&day) { 1.0 } else { 0.0 });
        #[allow(clippy::cast_precision_loss)]
        let angle = two_pi * day.day_of_year() as f64 / 365.25;
        out.doy_sin.push(angle.sin());
        out.doy_cos.push(angle.cos());
    }
    out
}

/// `rolling_level(s)`: the trailing 95th percentile over a year of hours (at least 60
/// days of values), 48 hours later, on the full hourly range of the series.
///
/// # Errors
///
/// `ValueError` for a series without instants (`pd.date_range(NaT, NaT)` raises).
pub fn rolling_level(s: &Series) -> Result<Series> {
    let (Some(&first), Some(&last)) = (s.index.iter().min(), s.index.iter().max()) else {
        return Err(Error::value("Neither `start` nor `end` can be NaT"));
    };
    let span = usize::try_from(last.abs_diff(first) / HOUR as u64)
        .map_err(|_| Error::value("index out of order"))?;
    if span > 120_000 {
        return Err(Error::value("hourly history exceeds 120000 hours"));
    }
    let full: Vec<Ns> = (0..=span)
        .map(|i| first + HOUR * i64::try_from(i).unwrap_or(i64::MAX))
        .collect();
    let values = s.reindex(&full);
    let level = npx::rolling_quantile(&values, LEVEL_WINDOW_H, LEVEL_MIN_H, LEVEL_QUANTILE);
    let shifted = (0..level.len())
        .map(|i| {
            i.checked_sub(LEVEL_LAG_H)
                .and_then(|j| level.get(j).copied())
                .unwrap_or(f64::NAN)
        })
        .collect();
    Ok(Series::new(full, shifted))
}

/// `current_level(meas_col)`: the 95th percentile of the last year of measured hours, NaN
/// with fewer than 60 days of them.
#[must_use]
pub fn current_level(meas_col: &Series) -> f64 {
    let present: Vec<f64> = meas_col
        .values
        .iter()
        .copied()
        .filter(|v| !v.is_nan())
        .collect();
    let tail = present
        .get(present.len().saturating_sub(LEVEL_WINDOW_H)..)
        .unwrap_or(&[]);
    if tail.len() >= LEVEL_MIN_H {
        npx::quantile(tail, LEVEL_QUANTILE)
    } else {
        f64::NAN
    }
}

/// The rows of a feature matrix (samples by features, C order).
fn matrix(rows: usize, columns: &[&[f64]]) -> Result<NdArray<f64>> {
    let width = columns.len();
    let mut data = Vec::with_capacity(rows.saturating_mul(width));
    for i in 0..rows {
        for column in columns {
            data.push(column.get(i).copied().unwrap_or(f64::NAN));
        }
    }
    NdArray::from_vec(&[rows, width], data).map_err(|e| Error::value(format!("{e:?}")))
}

/// The features of Stage A: the weather columns, then `hour`, `dow`, `holiday`,
/// `doy_sin`, `doy_cos`, then `level`.
pub(crate) fn stage_a_matrix(
    weather: &Frame,
    cal: &Calendar,
    level: &[f64],
) -> Result<NdArray<f64>> {
    #[allow(clippy::cast_precision_loss)]
    let hour: Vec<f64> = cal.hour.iter().map(|&h| h as f64).collect();
    #[allow(clippy::cast_precision_loss)]
    let dow: Vec<f64> = cal.dow.iter().map(|&d| d as f64).collect();
    let mut columns: Vec<&[f64]> = weather.columns.iter().map(Vec::as_slice).collect();
    columns.extend([
        hour.as_slice(),
        dow.as_slice(),
        cal.holiday.as_slice(),
        cal.doy_sin.as_slice(),
        cal.doy_cos.as_slice(),
        level,
    ]);
    matrix(weather.len(), &columns)
}

// ------------------------------------------------------------------ Stage A

/// The key of a monthly model: the month, the lead day and the target (its position in
/// [`STAGE_A_TARGETS`]).
pub type ModelKey = (Day, i64, usize);

/// One line of `StageA.audit`.
#[derive(Debug, Clone, PartialEq)]
pub struct Audit {
    /// The month.
    pub month: Day,
    /// The lead day.
    pub k: i64,
    /// The target, a name of [`STAGE_A_TARGETS`].
    pub target: &'static str,
    /// The training cutoff.
    pub cutoff: Ns,
    /// The training rows.
    pub rows: usize,
    /// The latest availability of a measurement used.
    pub max_meas_avail: Option<Ns>,
    /// The latest availability of a weather run used.
    pub max_weather_avail: Option<Ns>,
}

/// `StageA`: the monthly models of each target and lead day.
#[derive(Debug, Clone, PartialEq)]
pub struct StageA {
    /// The models; `None` where there were too few rows.
    pub models: BTreeMap<ModelKey, Option<HistGradientBoostingRegressor>>,
    /// The training log.
    pub audit: Vec<Audit>,
    /// The weight of the load error per target day; `None` disables the correction.
    pub load_error_weight: Option<Vec<(i64, f64)>>,
}

impl Default for StageA {
    fn default() -> Self {
        Self::new(Some(LOAD_ERROR_WEIGHT.to_vec()))
    }
}

/// `StageA.predict`: load and generation for each hour of D+1 to D+5.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StageAForecast {
    /// The hours of D+1 to D+5.
    pub index: Vec<Ns>,
    /// `load_mw`, with the load correction.
    pub load_mw: Vec<f64>,
    /// `wind_on_mw`.
    pub wind_on_mw: Vec<f64>,
    /// `wind_off_mw`.
    pub wind_off_mw: Vec<f64>,
    /// `pv_mw`, never negative.
    pub pv_mw: Vec<f64>,
    /// `n`: the target day of each hour.
    pub n: Vec<i64>,
    /// `K`: the weather lead of each hour.
    pub k: Vec<i64>,
    /// `resid_mw`: load minus wind and solar.
    pub resid_mw: Vec<f64>,
    /// `attrs["load_error_mw"]`.
    pub load_error_mw: f64,
}

impl StageAForecast {
    /// `sa.loc[mask, "resid_mw"]` as a series.
    #[must_use]
    pub fn resid_where(&self, keep: impl Fn(i64) -> bool) -> Series {
        let mask: Vec<bool> = self.n.iter().map(|&n| keep(n)).collect();
        Series::new(self.index.clone(), self.resid_mw.clone()).filter(&mask)
    }
}

impl StageA {
    /// `StageA(load_error_weight)`.
    #[must_use]
    pub fn new(load_error_weight: Option<Vec<(i64, f64)>>) -> Self {
        Self {
            models: BTreeMap::new(),
            audit: Vec::new(),
            load_error_weight,
        }
    }

    /// `has_month(m0)`.
    #[must_use]
    pub fn has_month(&self, m0: Day) -> bool {
        self.models.contains_key(&(m0, WEATHER_LEADS[0], 0))
    }

    /// `train_month(inputs, m0)`: every target and lead with the data available at 13:00
    /// local of the first day of the month.
    ///
    /// # Errors
    ///
    /// `KeyError` for a lead day without weather frame, `ValueError` for no measurements
    /// (`rolling_level`), the errors of the fit.
    pub fn train_month(&mut self, inputs: &Inputs, m0: Day) -> Result<()> {
        let cutoff = issue_time(m0);
        let ma = measurement_available_at(&inputs.meas.index);
        let keep: Vec<bool> = ma.iter().map(|&t| t <= cutoff).collect();
        let meas = inputs.meas.filter(&keep);
        let mut levels = Vec::with_capacity(STAGE_A_TARGETS.len());
        for c in 0..STAGE_A_TARGETS.len() {
            levels.push(rolling_level(&meas.column(c))?);
        }
        let cal_all = calendar_features(&meas.index);
        for k in WEATHER_LEADS {
            let w = lead_frame(&inputs.weather, k)?;
            let wk: Vec<bool> = weather_available_at(&w.index, k)
                .iter()
                .map(|&t| t <= cutoff)
                .collect();
            let w = w.filter(&wk);
            let idx = intersection(&meas.index, &w.index);
            for (tgt, name) in STAGE_A_TARGETS.iter().enumerate() {
                let key = (m0, k, tgt);
                let y = reindex(
                    &meas.index,
                    meas.columns.get(tgt).map_or(&[], Vec::as_slice),
                    &idx,
                );
                let ok: Vec<bool> = y.iter().map(|v| !v.is_nan()).collect();
                if ok.iter().filter(|o| **o).count() < MIN_TRAIN_ROWS {
                    self.models.insert(key, None);
                    continue;
                }
                let ids: Vec<Ns> = idx
                    .iter()
                    .zip(&ok)
                    .filter(|(_, o)| **o)
                    .map(|(&t, _)| t)
                    .collect();
                let yy: Vec<f64> = y.iter().copied().filter(|v| !v.is_nan()).collect();
                let positions: Vec<usize> = ids
                    .iter()
                    .filter_map(|&t| meas.index.binary_search(&t).ok())
                    .collect();
                let cal = take_calendar(&cal_all, &positions);
                let level = levels.get(tgt).map(|l| l.reindex(&ids)).unwrap_or_default();
                let x = stage_a_matrix(&w.reindex(&ids), &cal, &level)?;
                let model = HistGradientBoostingRegressor::fit(&x, &yy, &gbm_params())
                    .map_err(|e| Error::gbm(&e))?;
                self.models.insert(key, Some(model));
                self.audit.push(Audit {
                    month: m0,
                    k,
                    target: name,
                    cutoff,
                    rows: ids.len(),
                    max_meas_avail: measurement_available_at(&ids).into_iter().max(),
                    max_weather_avail: weather_available_at(&ids, k).into_iter().max(),
                });
            }
        }
        Ok(())
    }

    /// `export_month(m0)`: the entries of one month.
    #[must_use]
    pub fn export_month(
        &self,
        m0: Day,
    ) -> BTreeMap<ModelKey, Option<HistGradientBoostingRegressor>> {
        self.models
            .iter()
            .filter(|(k, _)| k.0 == m0)
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    }

    /// `import_month(state)`.
    pub fn import_month(
        &mut self,
        state: BTreeMap<ModelKey, Option<HistGradientBoostingRegressor>>,
    ) {
        self.models.extend(state);
    }

    /// `drop_months_before(m0)`.
    pub fn drop_months_before(&mut self, m0: Day) {
        self.models.retain(|k, _| k.0 >= m0);
    }

    /// `_predict(k, m0, hours, K)`: the four targets for some hours with one lead.
    fn predict_hours(
        &self,
        k: &Knowledge,
        m0: Day,
        hours: &[Ns],
        lead: i64,
    ) -> Result<[Vec<f64>; 4]> {
        let w = lead_frame(&k.weather, lead)?.reindex(hours);
        let cal = calendar_features(hours);
        let mut out: [Vec<f64>; 4] = Default::default();
        for (tgt, slot) in out.iter_mut().enumerate() {
            match self.models.get(&(m0, lead, tgt)) {
                Some(Some(model)) => {
                    let level = vec![current_level(&k.meas.column(tgt)); hours.len()];
                    let x = stage_a_matrix(&w, &cal, &level)?;
                    *slot = model.predict(&x).map_err(|e| Error::gbm(&e))?;
                }
                _ => *slot = vec![f64::NAN; hours.len()],
            }
        }
        // Solar generation cannot be negative (`clip(lower=0.0)` keeps NaN and -0.0).
        for v in &mut out[3] {
            if *v < 0.0 {
                *v = 0.0;
            }
        }
        for (i, none) in w.all_na().into_iter().enumerate() {
            if none {
                for column in &mut out {
                    if let Some(v) = column.get_mut(i) {
                        *v = f64::NAN;
                    }
                }
            }
        }
        Ok(out)
    }

    /// `load_error(k, m0)`: the mean load error (measurement minus model, MW) of the last
    /// 24 measured hours; 0.0 without a model, with measurements older than the issue time
    /// minus 48 hours, with fewer than 20 hours of measurement and model, or a result that
    /// is not finite; else bounded to ±6000 MW. Never fails.
    #[must_use]
    pub fn load_error(&self, k: &Knowledge, m0: Day) -> f64 {
        self.try_load_error(k, m0).unwrap_or(0.0)
    }

    fn try_load_error(&self, k: &Knowledge, m0: Day) -> Result<f64> {
        let model = self
            .models
            .get(&(m0, weather_lead(1), 0))
            .and_then(Option::as_ref);
        let measured = k.meas.column(0).dropna();
        let skip = measured.len().saturating_sub(24);
        let load = Series::new(
            measured.index.get(skip..).unwrap_or(&[]).to_vec(),
            measured.values.get(skip..).unwrap_or(&[]).to_vec(),
        );
        let Some(model) = model else { return Ok(0.0) };
        let Some(&latest) = load.index.iter().max() else {
            return Ok(0.0);
        };
        if latest < k.issue_utc.saturating_sub(LOAD_ERROR_MAX_AGE_H * HOUR) {
            return Ok(0.0);
        }
        let hours = &load.index;
        let w = lead_frame(&k.weather, weather_lead(1))?.reindex(hours);
        let level = vec![current_level(&k.meas.column(0)); hours.len()];
        let x = stage_a_matrix(&w, &calendar_features(hours), &level)?;
        let predicted = model.predict(&x).map_err(|e| Error::gbm(&e))?;
        let none = w.all_na();
        let errors: Vec<f64> = load
            .values
            .iter()
            .zip(&predicted)
            .zip(&none)
            .filter(|((l, m), n)| !l.is_nan() && !m.is_nan() && !**n)
            .map(|((l, m), _)| l - m)
            .collect();
        if errors.len() < LOAD_ERROR_MIN_HOURS {
            return Ok(0.0);
        }
        let err = npx::mean(&errors);
        if !err.is_finite() {
            return Ok(0.0);
        }
        Ok(np::clip(err, -LOAD_ERROR_LIMIT_MW, LOAD_ERROR_LIMIT_MW))
    }

    /// `predict(k, inputs, auto_train, month)`: load and generation for each hour of D+1
    /// to D+5, with the residual load, target day and lead; the load carries the load
    /// correction.
    ///
    /// # Errors
    ///
    /// `MissingModel` without a model of the month (and without `auto_train` and inputs),
    /// the errors of training and prediction.
    pub fn predict(
        &mut self,
        k: &Knowledge,
        inputs: Option<&Inputs>,
        auto_train: bool,
        month: Option<Day>,
    ) -> Result<StageAForecast> {
        let m0 = month.unwrap_or_else(|| month_start(k.day));
        if !self.has_month(m0) {
            match inputs {
                Some(inputs) if auto_train => self.train_month(inputs, m0)?,
                _ => {
                    return Err(Error::new(
                        "MissingModel",
                        format!("No stage A model for {}", m0.iso()),
                    ));
                }
            }
        }
        let mut out = StageAForecast::default();
        for n in [1, 2, 3, 4, 5] {
            let hours = local_day_hours(k.day.plus_days(n));
            let lead = weather_lead(n);
            let [load, won, woff, pv] = self.predict_hours(k, m0, &hours, lead)?;
            out.n.extend(std::iter::repeat_n(n, hours.len()));
            out.k.extend(std::iter::repeat_n(lead, hours.len()));
            out.index.extend(hours);
            out.load_mw.extend(load);
            out.wind_on_mw.extend(won);
            out.wind_off_mw.extend(woff);
            out.pv_mw.extend(pv);
        }
        let load_error = match &self.load_error_weight {
            None => 0.0,
            Some(_) => self.load_error(k, m0),
        };
        if let Some(weights) = &self.load_error_weight
            && load_error != 0.0
        {
            for (load, n) in out.load_mw.iter_mut().zip(&out.n) {
                let factor = weights
                    .iter()
                    .find(|(day, _)| day == n)
                    .map_or(0.0, |(_, w)| *w);
                *load += factor * load_error;
            }
        }
        out.load_error_mw = load_error;
        out.resid_mw = (0..out.index.len())
            .map(|i| out.load_mw[i] - out.wind_on_mw[i] - out.wind_off_mw[i] - out.pv_mw[i])
            .collect();
        Ok(out)
    }
}

/// The calendar features at some positions.
fn take_calendar(cal: &Calendar, positions: &[usize]) -> Calendar {
    let pick_i = |v: &[i64]| {
        positions
            .iter()
            .filter_map(|&i| v.get(i).copied())
            .collect()
    };
    let pick_f = |v: &[f64]| {
        positions
            .iter()
            .filter_map(|&i| v.get(i).copied())
            .collect()
    };
    Calendar {
        hour: pick_i(&cal.hour),
        dow: pick_i(&cal.dow),
        holiday: pick_f(&cal.holiday),
        doy_sin: pick_f(&cal.doy_sin),
        doy_cos: pick_f(&cal.doy_cos),
    }
}

// ------------------------------------------------------------------ Stage B

/// `_curve_X(resid_mw, idx)`: residual load in GW, local hour and weekend (weekday 5 or
/// 6, or a holiday) as 0.0 or 1.0.
///
/// # Errors
///
/// None in practice (the shape is built here).
pub fn curve_x(resid_mw: &[f64], idx: &[Ns]) -> Result<NdArray<f64>> {
    let cal = calendar_features(idx);
    let resid_gw: Vec<f64> = resid_mw.iter().map(|r| r / 1000.0).collect();
    #[allow(clippy::cast_precision_loss)]
    let hour: Vec<f64> = cal.hour.iter().map(|&h| h as f64).collect();
    let weekend: Vec<f64> = cal
        .dow
        .iter()
        .zip(&cal.holiday)
        .map(|(&d, &h)| if d >= 5 || h > 0.0 { 1.0 } else { 0.0 })
        .collect();
    matrix(idx.len(), &[&resid_gw, &hour, &weekend])
}

/// `_knee_base(resid_mw, price, knee_quantile, base_quantile)`: the knee (MW) and the
/// base price (ct/kWh) of a learning window; `None` with fewer than 10 hours between the
/// quantiles or a base price that is not positive.
#[must_use]
pub fn knee_base(
    resid_mw: &[f64],
    price: &[f64],
    knee_quantile: f64,
    base_quantile: f64,
) -> Option<(f64, f64)> {
    let knee = npx::quantile(resid_mw, knee_quantile);
    let low = npx::quantile(resid_mw, base_quantile);
    let band: Vec<f64> = resid_mw
        .iter()
        .zip(price)
        .filter(|(r, _)| **r >= low && **r <= knee)
        .map(|(_, &p)| p)
        .collect();
    if band.len() < TAIL_MIN_BASE_ROWS {
        return None;
    }
    let base = npx::median(&band);
    (base > 0.0).then_some((knee, base))
}

/// `tail_line(resid_mw, price, w0, knee_quantile, base_quantile)`: intercept and growth
/// (1/GW) of `ln(price / base price)` above the knee, from the weeks before `w0` only;
/// `(0.0, 0.0)` when the history is too short.
#[must_use]
pub fn tail_line(
    resid_mw: &Series,
    price: &Series,
    w0: Day,
    knee_quantile: f64,
    base_quantile: f64,
) -> (f64, f64) {
    // `pd.concat(..., join="inner").dropna().sort_index()` before the Monday.
    let end = local_midnight_utc(w0);
    let mut rows: Vec<(Ns, f64, f64)> = Vec::new();
    for (i, &t) in resid_mw.index.iter().enumerate() {
        if t >= end {
            continue;
        }
        let (Some(&r), Some(p)) = (
            resid_mw.values.get(i),
            crate::frame::position(&price.index, t).and_then(|j| price.values.get(j)),
        ) else {
            continue;
        };
        if !r.is_nan() && !p.is_nan() {
            rows.push((t, r, *p));
        }
    }
    rows.sort_by_key(|row| row.0);
    let Some(&(first_t, _, _)) = rows.first() else {
        return (0.0, 0.0);
    };
    let idx: Vec<Ns> = rows.iter().map(|row| row.0).collect();
    let r: Vec<f64> = rows.iter().map(|row| row.1).collect();
    let p: Vec<f64> = rows.iter().map(|row| row.2).collect();
    let span = 7 * CURVE_WEEKS;
    let first = week_start(cal::local_day(first_t)).plus_days(span);
    let mut mondays = Vec::new();
    let mut monday = first;
    while monday < w0 {
        mondays.push(monday);
        monday = monday.plus_days(7);
    }
    if mondays.is_empty() {
        return (0.0, 0.0);
    }
    let cut = |d: Day| idx.partition_point(|&t| t < local_midnight_utc(d));
    let mut xs: Vec<f64> = Vec::new();
    let mut ys: Vec<f64> = Vec::new();
    for &w in &mondays {
        let (lo, mid, hi) = (cut(w.plus_days(-span)), cut(w), cut(w.plus_days(7)));
        if mid - lo < MIN_CURVE_ROWS {
            continue;
        }
        let (Some(rw), Some(pw)) = (r.get(lo..mid), p.get(lo..mid)) else {
            continue;
        };
        let Some((knee, base)) = knee_base(rw, pw, knee_quantile, base_quantile) else {
            continue;
        };
        for i in mid..hi {
            let (Some(&ri), Some(&pi)) = (r.get(i), p.get(i)) else {
                continue;
            };
            if ri > knee && pi > 1.0 {
                xs.push((ri - knee) / 1000.0);
                ys.push((pi / base).ln());
            }
        }
    }
    if xs.is_empty() {
        return (0.0, 0.0);
    }
    let variance = npx::var(&xs);
    if xs.len() < TAIL_MIN_ROWS || variance <= 0.0 {
        return (0.0, 0.0);
    }
    let growth = npx::py_min(
        npx::py_max(npx::cov(&xs, &ys) / variance, 0.0),
        CURVE_TAIL_GROWTH_MAX,
    );
    (npx::mean(&ys) - growth * npx::mean(&xs), growth)
}

/// A fitted price curve: the plain tree, or the tree with the upper branch.
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    /// The plain monotonic tree.
    Tree(HistGradientBoostingRegressor),
    /// `TailCurve`.
    Tail(TailCurve),
}

impl Curve {
    /// `mdl.predict(X)`.
    ///
    /// # Errors
    ///
    /// The errors of the prediction of the tree.
    pub fn predict(&self, x: &NdArray<f64>) -> Result<Vec<f64>> {
        match self {
            Self::Tree(tree) => tree.predict(x).map_err(|e| Error::gbm(&e)),
            Self::Tail(tail) => tail.predict(x),
        }
    }

    /// `mdl.predict_tree(X)` of a `TailCurve`, `mdl.predict(X)` of a plain tree.
    ///
    /// # Errors
    ///
    /// The errors of the prediction of the tree.
    pub fn predict_tree(&self, x: &NdArray<f64>) -> Result<Vec<f64>> {
        match self {
            Self::Tree(tree) => tree.predict(x).map_err(|e| Error::gbm(&e)),
            Self::Tail(tail) => tail.predict_tree(x),
        }
    }
}

/// `TailCurve`: the tree up to the knee, above it never flatter than its own line
/// `base * exp(intercept + growth * (r - knee_gw))`.
#[derive(Debug, Clone, PartialEq)]
pub struct TailCurve {
    /// The tree.
    pub tree: HistGradientBoostingRegressor,
    /// The knee in GW.
    pub knee_gw: f64,
    /// The base price in ct/kWh.
    pub base: f64,
    /// The intercept of the line.
    pub intercept: f64,
    /// The growth of the line in 1/GW.
    pub growth: f64,
}

impl TailCurve {
    /// `predict_tree(X)`: the plain tree.
    ///
    /// # Errors
    ///
    /// The errors of the prediction of the tree.
    pub fn predict_tree(&self, x: &NdArray<f64>) -> Result<Vec<f64>> {
        self.tree.predict(x).map_err(|e| Error::gbm(&e))
    }

    /// `predict(X)`: the tree, above the knee at least the line.
    ///
    /// # Errors
    ///
    /// The errors of the prediction of the tree.
    pub fn predict(&self, x: &NdArray<f64>) -> Result<Vec<f64>> {
        let mut out = self.predict_tree(x)?;
        let width = x.shape().get(1).copied().unwrap_or(1).max(1);
        for (value, row) in out.iter_mut().zip(x.as_slice().chunks_exact(width)) {
            let r = row.first().copied().unwrap_or(f64::NAN);
            if r > self.knee_gw && self.growth > 0.0 {
                let line = self.base * (self.intercept + self.growth * (r - self.knee_gw)).exp();
                *value = np::maximum(*value, line);
            }
        }
        Ok(out)
    }
}

/// `PriceCurve`: the weekly price curves of the residual load.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceCurve {
    /// The curve of each week; `None` where there were too few rows.
    pub curves: BTreeMap<Day, Option<Curve>>,
    /// The anchor threshold of each week (MW).
    pub thresholds: BTreeMap<Day, f64>,
    /// `anchor_normal_quantile`.
    pub anchor_normal_quantile: Option<f64>,
    /// `tail_knee_quantile`.
    pub tail_knee_quantile: Option<f64>,
    /// `tail_base_quantile`.
    pub tail_base_quantile: f64,
}

impl Default for PriceCurve {
    fn default() -> Self {
        Self::new(
            CURVE_TAIL_KNEE_QUANTILE,
            CURVE_TAIL_BASE_QUANTILE,
            ANCHOR_NORMAL_QUANTILE,
        )
    }
}

/// The residual load of measurement rows: load minus onshore, offshore and solar.
fn residual_load(meas: &Frame) -> Vec<f64> {
    (0..meas.len())
        .map(|i| {
            let v = |c: usize| {
                meas.columns
                    .get(c)
                    .and_then(|col| col.get(i))
                    .copied()
                    .unwrap_or(f64::NAN)
            };
            v(0) - v(1) - v(2) - v(3)
        })
        .collect()
}

impl PriceCurve {
    /// `PriceCurve(tail_knee_quantile, tail_base_quantile, anchor_normal_quantile)`.
    #[must_use]
    pub fn new(
        tail_knee_quantile: Option<f64>,
        tail_base_quantile: f64,
        anchor_normal_quantile: Option<f64>,
    ) -> Self {
        Self {
            curves: BTreeMap::new(),
            thresholds: BTreeMap::new(),
            anchor_normal_quantile,
            tail_knee_quantile,
            tail_base_quantile,
        }
    }

    /// `curve(inputs, day)`: the curve of the week of the day, trained once.
    ///
    /// # Errors
    ///
    /// The errors of the fit.
    pub fn curve(&mut self, inputs: &Inputs, day: Day) -> Result<Option<&Curve>> {
        let w0 = week_start(day);
        if !self.curves.contains_key(&w0) {
            let trained = self.train(inputs, w0)?;
            self.curves.insert(w0, trained);
        }
        Ok(self.curves.get(&w0).and_then(Option::as_ref))
    }

    fn train(&mut self, inputs: &Inputs, w0: Day) -> Result<Option<Curve>> {
        let cutoff = issue_time(w0);
        let ma = measurement_available_at(&inputs.meas.index);
        let known = inputs
            .meas
            .filter(&ma.iter().map(|&t| t <= cutoff).collect::<Vec<_>>());
        let start = local_midnight_utc(w0.plus_days(-7 * CURVE_WEEKS));
        let meas = known.filter(&known.index.iter().map(|&t| t >= start).collect::<Vec<_>>());
        let resid = residual_load(&meas);
        let pa = price_available_at(&inputs.price.index);
        let known_price = inputs
            .price
            .filter(&pa.iter().map(|&t| t <= cutoff).collect::<Vec<_>>());
        let price = known_price.reindex(&meas.index);
        let ok: Vec<bool> = resid
            .iter()
            .zip(&price)
            .map(|(r, p)| !r.is_nan() && !p.is_nan())
            .collect();
        if ok.iter().filter(|o| **o).count() < MIN_CURVE_ROWS {
            return Ok(None);
        }
        let pick = |v: &[f64]| -> Vec<f64> {
            v.iter()
                .zip(&ok)
                .filter(|(_, o)| **o)
                .map(|(&x, _)| x)
                .collect()
        };
        let ids: Vec<Ns> = meas
            .index
            .iter()
            .zip(&ok)
            .filter(|(_, o)| **o)
            .map(|(&t, _)| t)
            .collect();
        let resid_ok = pick(&resid);
        let price_ok = pick(&price);
        let tree = HistGradientBoostingRegressor::fit(
            &curve_x(&resid_ok, &ids)?,
            &price_ok,
            &curve_params(),
        )
        .map_err(|e| Error::gbm(&e))?;
        if let Some(q) = self.anchor_normal_quantile {
            self.thresholds.insert(w0, npx::quantile(&resid_ok, q));
        }
        let mut curve = Curve::Tree(tree);
        if let Some(knee_q) = self.tail_knee_quantile {
            let kb = knee_base(&resid_ok, &price_ok, knee_q, self.tail_base_quantile);
            let known_resid = Series::new(known.index.clone(), residual_load(&known));
            let (intercept, growth) = tail_line(
                &known_resid,
                &known_price,
                w0,
                knee_q,
                self.tail_base_quantile,
            );
            if let (Some((knee, base)), true) = (kb, growth > 0.0)
                && let Curve::Tree(tree) = curve
            {
                curve = Curve::Tail(TailCurve {
                    tree,
                    knee_gw: knee / 1000.0,
                    base,
                    intercept,
                    growth,
                });
            }
        }
        Ok(Some(curve))
    }

    /// `price_from_resid(inputs, day, resid, tail)`: residual load (MW) to prices
    /// (ct/kWh); `tail=false` gives the plain tree.
    ///
    /// # Errors
    ///
    /// The errors of training and prediction.
    pub fn price_from_resid(
        &mut self,
        inputs: &Inputs,
        day: Day,
        resid: &Series,
        tail: bool,
    ) -> Result<Series> {
        let n = resid.len();
        let Some(model) = self.curve(inputs, day)? else {
            return Ok(Series::new(resid.index.clone(), vec![f64::NAN; n]));
        };
        let ok: Vec<bool> = resid.values.iter().map(|v| !v.is_nan()).collect();
        let mut out = vec![f64::NAN; n];
        if ok.iter().any(|o| *o) {
            let values: Vec<f64> = resid
                .values
                .iter()
                .copied()
                .filter(|v| !v.is_nan())
                .collect();
            let index: Vec<Ns> = resid
                .index
                .iter()
                .zip(&ok)
                .filter(|(_, o)| **o)
                .map(|(&t, _)| t)
                .collect();
            let x = curve_x(&values, &index)?;
            let predicted = if tail {
                model.predict(&x)?
            } else {
                model.predict_tree(&x)?
            };
            let mut it = predicted.into_iter();
            for (slot, keep) in out.iter_mut().zip(&ok) {
                if *keep {
                    *slot = it.next().unwrap_or(f64::NAN);
                }
            }
        }
        Ok(Series::new(resid.index.clone(), out))
    }

    /// `anchor_threshold(inputs, day)`: the residual load (MW) between normal and
    /// scarcity hours of the week's curve; `None` without quantile or curve.
    ///
    /// # Errors
    ///
    /// The errors of training the curve.
    pub fn anchor_threshold(&mut self, inputs: &Inputs, day: Day) -> Result<Option<f64>> {
        if self.curve(inputs, day)?.is_none() {
            return Ok(None);
        }
        Ok(self.thresholds.get(&week_start(day)).copied())
    }

    /// `drop_weeks_before(w0)`.
    pub fn drop_weeks_before(&mut self, w0: Day) {
        self.curves.retain(|k, _| *k >= w0);
        self.thresholds.retain(|k, _| *k >= w0);
    }
}

/// `DayForecast`: prices and residual load for each target hour of an issue day.
#[derive(Debug, Clone, PartialEq)]
pub struct DayForecast {
    /// The issue day.
    pub day: Day,
    /// The prices in ct/kWh by target hour.
    pub point: Series,
    /// The residual load in MW by target hour.
    pub resid_hat: Series,
    /// The undamped anchor over all known D+1 hours.
    pub offset: f64,
    /// The D+1 hours of the anchor.
    pub anchor_hours: usize,
    /// The undamped anchor over the normal D+1 hours.
    pub offset_normal: Option<f64>,
    /// The normal D+1 hours.
    pub anchor_hours_normal: Option<usize>,
    /// The threshold between normal and scarcity hours.
    pub threshold_mw: Option<f64>,
    /// What is added to the curve price, by target hour.
    pub adjustment: Option<Series>,
}

/// `anchor_forecast(k, sa, base_all, d1, threshold_mw)`: the curve prices anchored to the
/// known D+1 price level, damped by lead day.
#[must_use]
pub fn anchor_forecast(
    k: &Knowledge,
    sa: &StageAForecast,
    base_all: &Series,
    d1: &Series,
    threshold_mw: Option<f64>,
) -> DayForecast {
    let actual = k.price.reindex(&d1.index);
    let diff = Series::new(
        d1.index.clone(),
        actual.iter().zip(&d1.values).map(|(a, b)| a - b).collect(),
    )
    .dropna();
    let anchored = diff.len() >= 20;
    let offset = if anchored {
        npx::mean(&diff.values)
    } else {
        0.0
    };
    let targets = k.all_target_hours();
    let vals = base_all.reindex(&targets);
    let damp: Vec<f64> = TARGET_DAYS
        .iter()
        .flat_map(|&n| std::iter::repeat_n(damping(n).unwrap_or(f64::NAN), k.target_hours(n).len()))
        .collect();
    let resid = sa.resid_where(|n| n >= 2).reindex(&targets);
    let mut offset_normal = offset;
    let mut hours_normal = diff.len();
    let adjustment: Vec<f64> = match threshold_mw {
        None => damp.iter().map(|d| d * offset).collect(),
        Some(threshold) => {
            let r1 = sa.resid_where(|n| n == 1).reindex(&diff.index);
            let normal: Vec<bool> = r1.iter().map(|&r| r < threshold).collect();
            hours_normal = normal.iter().filter(|n| **n).count();
            offset_normal = if anchored && hours_normal >= ANCHOR_NORMAL_MIN_HOURS {
                npx::mean(&diff.filter(&normal).values)
            } else {
                0.0
            };
            damp.iter()
                .zip(&resid)
                .map(|(d, &r)| d * if r < threshold { offset_normal } else { offset })
                .collect()
        }
    };
    let point: Vec<f64> = vals.iter().zip(&adjustment).map(|(v, a)| v + a).collect();
    DayForecast {
        day: k.day,
        point: Series::new(targets.clone(), point),
        resid_hat: Series::new(targets.clone(), resid),
        offset,
        anchor_hours: diff.len(),
        offset_normal: Some(offset_normal),
        anchor_hours_normal: Some(hours_normal),
        threshold_mw,
        adjustment: Some(Series::new(targets, adjustment)),
    }
}

/// `forecast_day(inputs, k, stage_a, curve, auto_train, month)`: D+2 to D+5 with the D+1
/// anchor.
///
/// # Errors
///
/// The errors of Stage A and of the curve.
pub fn forecast_day(
    inputs: &Inputs,
    k: &Knowledge,
    stage_a: &mut StageA,
    curve: &mut PriceCurve,
    auto_train: bool,
    month: Option<Day>,
) -> Result<DayForecast> {
    let sa = stage_a.predict(k, Some(inputs), auto_train, month)?;
    forecast_from_stage_a(inputs, k, &sa, curve)
}

/// The part of `forecast_day` after `stage_a.predict`.
///
/// # Errors
///
/// The errors of the curve.
pub fn forecast_from_stage_a(
    inputs: &Inputs,
    k: &Knowledge,
    sa: &StageAForecast,
    curve: &mut PriceCurve,
) -> Result<DayForecast> {
    let all = Series::new(sa.index.clone(), sa.resid_mw.clone());
    let p = curve.price_from_resid(inputs, k.day, &all, true)?;
    let d1 = curve.price_from_resid(inputs, k.day, &sa.resid_where(|n| n == 1), false)?;
    let later: Vec<bool> = sa.n.iter().map(|&n| n >= 2).collect();
    let threshold = curve.anchor_threshold(inputs, k.day)?;
    Ok(anchor_forecast(k, sa, &p.filter(&later), &d1, threshold))
}

// ------------------------------------------------------------------ uncertainty

/// `hour_keys(t)`: the local hour of each instant and its occurrence on that date.
#[must_use]
pub fn hour_keys(t: &[Ns]) -> Vec<(i64, i64)> {
    let mut seen: HashMap<(Day, i64), i64> = HashMap::new();
    t.iter()
        .map(|&x| {
            let hour = cal::local_hour(x);
            let count = seen.entry((cal::local_day(x), hour)).or_insert(0);
            let occ = *count;
            *count += 1;
            (hour, occ)
        })
        .collect()
}

/// `target_keys(k)`: each target hour as day offset, local hour and occurrence.
#[must_use]
pub fn target_keys(k: &Knowledge) -> Vec<(i64, i64, i64)> {
    TARGET_DAYS
        .iter()
        .flat_map(|&n| {
            hour_keys(&k.target_hours(n))
                .into_iter()
                .map(move |(h, o)| (n, h, o))
        })
        .collect()
}

/// The errors of one target day of a record.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordDay {
    /// The local hours.
    pub hour: Vec<i64>,
    /// The occurrences of the local hours.
    pub occ: Vec<i64>,
    /// The residual-load errors (MW).
    pub e_r: Vec<f64>,
    /// The price errors (ct/kWh).
    pub e_p: Vec<f64>,
}

/// An entry of the error history: `{"day": ..., "n": {"2": {...}, ...}}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorRecord {
    /// The issue day, ISO text.
    pub day: String,
    /// The target days by their text (`"2"` to `"5"`), in order.
    pub n: Vec<(String, RecordDay)>,
}

/// `error_record(inputs, curve, fc)`: the load and price errors of an issue once every
/// target hour is known; `None` before.
///
/// # Errors
///
/// The errors of the curve.
pub fn error_record(
    inputs: &Inputs,
    curve: &mut PriceCurve,
    fc: &DayForecast,
) -> Result<Option<ErrorRecord>> {
    let idx = &fc.point.index;
    let meas = inputs.meas.reindex(idx);
    let act_resid = Series::new(idx.clone(), residual_load(&meas));
    let act_price = inputs.price.reindex(idx);
    let f_act = curve.price_from_resid(inputs, fc.day, &act_resid, true)?;
    let f_hat = curve.price_from_resid(inputs, fc.day, &fc.resid_hat, true)?;
    let delta: Vec<f64> = fc
        .point
        .values
        .iter()
        .zip(&f_hat.values)
        .map(|(a, b)| a - b)
        .collect();
    let e_r = Series::new(
        idx.clone(),
        act_resid
            .values
            .iter()
            .zip(&fc.resid_hat.values)
            .map(|(a, b)| a - b)
            .collect(),
    );
    let e_p = Series::new(
        idx.clone(),
        (0..idx.len())
            .map(|i| act_price[i] - f_act.values[i] - delta[i])
            .collect(),
    );
    let mut rec = ErrorRecord {
        day: fc.day.iso(),
        n: Vec::new(),
    };
    for n in TARGET_DAYS {
        let hrs = local_day_hours(fc.day.plus_days(n));
        let er = e_r.reindex(&hrs);
        let ep = e_p.reindex(&hrs);
        let ok = er.iter().zip(&ep).all(|(a, b)| !a.is_nan() && !b.is_nan());
        if hrs.len() < 23 || !ok {
            return Ok(None);
        }
        let (hour, occ) = hour_keys(&hrs).into_iter().unzip();
        rec.n.push((
            n.to_string(),
            RecordDay {
                hour,
                occ,
                e_r: er,
                e_p: ep,
            },
        ));
    }
    Ok(Some(rec))
}

/// Which errors `_align` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// `"e_r"`.
    ER,
    /// `"e_p"`.
    EP,
}

/// `_align(rec, keys, field)`: the errors of a record at the target keys of another
/// issue; a repeated hour missing there takes the first occurrence, a missing hour 0.0.
#[must_use]
pub fn align(rec: &ErrorRecord, keys: &[(i64, i64, i64)], field: Field) -> Vec<f64> {
    let mut table: HashMap<(i64, i64, i64), f64> = HashMap::new();
    for (n, d) in &rec.n {
        let Ok(n) = n.trim().parse::<i64>() else {
            continue;
        };
        let values = match field {
            Field::ER => &d.e_r,
            Field::EP => &d.e_p,
        };
        for ((h, o), v) in d.hour.iter().zip(&d.occ).zip(values) {
            table.insert((n, *h, *o), *v);
        }
    }
    keys.iter()
        .map(|&(n, h, o)| {
            table
                .get(&(n, h, o))
                .or_else(|| table.get(&(n, h, 0)))
                .copied()
                .unwrap_or(0.0)
        })
        .collect()
}

/// `usable_records(records, day)`: the issues of the last 120 days whose target days were
/// known by D (D+5 at most the day before), sorted by their day.
///
/// # Errors
///
/// `ValueError` for a key that is no ISO date.
pub fn usable_records(records: &[(String, ErrorRecord)], day: Day) -> Result<Vec<&ErrorRecord>> {
    let mut out = Vec::new();
    let max_target = TARGET_DAYS.iter().copied().max().unwrap_or(5);
    for (d_s, rec) in records {
        let d = Day::parse(d_s)?;
        if d >= day.plus_days(-WINDOW_DAYS) && d.plus_days(max_target) <= day.plus_days(-1) {
            out.push(rec);
        }
    }
    out.sort_by(|a, b| a.day.cmp(&b.day));
    Ok(out)
}

/// `daily_means(price)`: the means of the local days with at least 23 prices.
#[must_use]
pub fn daily_means(price: &Series) -> Vec<(Day, f64)> {
    let days: Vec<Day> = price.index.iter().map(|&t| cal::local_day(t)).collect();
    let mut keys: Vec<Day> = Vec::new();
    let mut codes = Vec::with_capacity(days.len());
    let sorted = days.windows(2).all(|w| matches!(w, [a, b] if a <= b));
    if sorted {
        for d in &days {
            if keys.last() != Some(d) {
                keys.push(*d);
            }
            codes.push(keys.len() - 1);
        }
    } else {
        keys = days.clone();
        keys.sort_unstable();
        keys.dedup();
        codes = days
            .iter()
            .filter_map(|d| keys.binary_search(d).ok())
            .collect();
    }
    let (means, counts) = if sorted {
        npx::group_mean_sorted(&price.values, &codes, keys.len())
    } else {
        // Not sorted: pandas takes the Kahan sums of `group_mean`.
        let mut with_nan = price.values.clone();
        with_nan.push(f64::NAN);
        let mut codes = codes.clone();
        codes.push(usize::MAX);
        npx::group_mean_sorted(&with_nan, &codes, keys.len())
    };
    keys.into_iter()
        .zip(means)
        .zip(counts)
        .filter(|(_, c)| *c >= 23)
        .map(|((d, m), _)| (d, m))
        .collect()
}

/// `level_asof(dm, last_day)`: the mean of the known daily means of the 28 days up to
/// `last_day`, at least 2.0; NaN with fewer than 20 known days.
#[must_use]
pub fn level_asof(dm: &[(Day, f64)], last_day: Day) -> f64 {
    let lookup: HashMap<Day, f64> = dm.iter().copied().collect();
    let v: Vec<f64> = (0..LEVEL_DAYS)
        .filter_map(|i| lookup.get(&last_day.plus_days(-i)).copied())
        .filter(|v| !v.is_nan())
        .collect();
    if v.len() >= LEVEL_MIN_DAYS {
        npx::py_max(npx::mean(&v), LEVEL_FLOOR)
    } else {
        f64::NAN
    }
}

/// `residual_scenarios(inputs, k, curve, fc, records, level_scale)`: price scenarios
/// (ct/kWh), one row per usable historical issue, one column per target hour.
///
/// # Errors
///
/// `ValueError("Only n usable error days (need 40)")`, the errors of the curve.
pub fn residual_scenarios(
    inputs: &Inputs,
    k: &Knowledge,
    curve: &mut PriceCurve,
    fc: &DayForecast,
    records: &[(String, ErrorRecord)],
    level_scale: bool,
) -> Result<Vec<Vec<f64>>> {
    let recs = usable_records(records, k.day)?;
    if recs.len() < MIN_DAYS {
        return Err(Error::value(format!(
            "Only {} usable error days (need {MIN_DAYS})",
            recs.len()
        )));
    }
    let keys = target_keys(k);
    let idx = &fc.point.index;
    let r_hat = &fc.resid_hat;
    let f_now = curve.price_from_resid(inputs, k.day, r_hat, true)?;
    let delta: Vec<f64> = fc
        .point
        .values
        .iter()
        .zip(&f_now.values)
        .map(|(a, b)| a - b)
        .collect();
    let e_r: Vec<Vec<f64>> = recs.iter().map(|r| align(r, &keys, Field::ER)).collect();
    let mut e_p: Vec<Vec<f64>> = recs.iter().map(|r| align(r, &keys, Field::EP)).collect();
    if level_scale {
        let dm = daily_means(&k.price);
        let l_now = level_asof(&dm, k.day.plus_days(1));
        for (row, rec) in e_p.iter_mut().zip(&recs) {
            let g = level_asof(&dm, Day::parse(&rec.day)?.plus_days(1));
            let g = if g.is_finite() && l_now.is_finite() {
                l_now / g
            } else {
                1.0
            };
            let scale = np::clip(g, SCALE_CLIP.0, SCALE_CLIP.1);
            for v in row.iter_mut() {
                *v *= scale;
            }
        }
    }
    let h = idx.len();
    let mut flat_resid = Vec::with_capacity(recs.len().saturating_mul(h));
    let mut flat_index = Vec::with_capacity(recs.len().saturating_mul(h));
    for row in &e_r {
        for (i, e) in row.iter().enumerate() {
            flat_resid.push(r_hat.values.get(i).copied().unwrap_or(f64::NAN) + e);
            flat_index.push(idx.get(i).copied().unwrap_or(0));
        }
    }
    // A series of repeated instants: `price_from_resid` only reads it in order.
    let price_s =
        curve.price_from_resid(inputs, k.day, &Series::new(flat_index, flat_resid), true)?;
    Ok(e_p
        .iter()
        .enumerate()
        .map(|(s, row)| {
            row.iter()
                .enumerate()
                .map(|(i, e)| {
                    price_s.values.get(s * h + i).copied().unwrap_or(f64::NAN) + delta[i] + e
                })
                .collect()
        })
        .collect())
}

/// `scenario_quantiles(scen)`: the 10th to 90th percentiles of each hour (5 rows).
#[must_use]
pub fn scenario_quantiles(scen: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let h = scen.first().map_or(0, Vec::len);
    let mut out = vec![Vec::with_capacity(h); QUANTILES.len()];
    for i in 0..h {
        let column: Vec<f64> = scen
            .iter()
            .map(|row| row.get(i).copied().unwrap_or(f64::NAN))
            .collect();
        for (row, q) in out.iter_mut().zip(npx::quantiles(&column, &QUANTILES)) {
            row.push(q);
        }
    }
    out
}

/// The hours of the knowledge's target day `n` (for callers that hold only a day).
#[must_use]
pub fn target_hours_of(day: Day, n: i64) -> Vec<Ns> {
    local_day_hours(day.plus_days(n))
}
