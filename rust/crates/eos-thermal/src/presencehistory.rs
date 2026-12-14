//! `prediction/presence.py` beyond its models: the presence forecast from the measured
//! history (`forecast_presence` and its Markov chain) and the provider `PresenceHistory`.
//!
//! The computation runs on plain vectors where the reference uses numpy and pandas: the
//! time axis is epoch seconds, the local clock comes from `eos-time`, the logistic fit
//! solves its Newton steps with Gaussian elimination. Numbers agree with the reference
//! within the parity bar (1e-9 relative), not bit for bit.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::{Arc, OnceLock};

use eos_core::pathlib::{Fs, PyPath};
use eos_numeric::{np, py};
use eos_providersettings::base::settings_base_model;
use eos_providersettings::prediction::presence::presence_common_settings;
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{Config, Extra, Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::{as_datetime, from_datetime};
use eos_time::datetime::{DateTime, DtClass, Units, convert, utc_from_timestamp};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::pystr;
use eos_time::timedelta::Num;
use eos_time::tz::{self, Tz};

use crate::error::{Error, Result};
use crate::fields::{float_of, get, items_of, str_dict};
use crate::presence::{
    pendulum_timezone, presence_absence, presence_correction, presence_estimate,
    pydantic_base_config, resolve,
};
use crate::quality::{MeasurementSample, SampleStatus};
use crate::thermalabsences::{AbsenceStore, StoreIo, clock_now, instant};

/// `_SLOT_SECONDS`: a quarter hour.
const SLOT_SECONDS: i64 = 900;
/// `_SLOT_SECONDS` as a float.
const SLOT: f64 = 900.0;
/// `_PROFILE_LEAD`: quarter hours (two days) the profile runs in before the current one.
const PROFILE_LEAD: i64 = 192;
/// `_OCCUPIED_SHARE`: a slot counts as occupied if the held presence covers half of it.
const OCCUPIED_SHARE: f64 = 0.5;
/// The most prospective intervals of one forecast.
pub const MAX_STARTS: usize = 288;

/// One rate model of `_RATE_MODELS`: harmonics of the time of day, whether workdays and
/// weekends share them (with a weekend offset), and the L2 strength.
struct RateModel {
    harmonics: usize,
    shared: bool,
    strength: f64,
}

/// `_RATE_MODELS["enter"]`.
const ENTER: RateModel = RateModel {
    harmonics: 6,
    shared: true,
    strength: 1.0,
};
/// `_RATE_MODELS["leave"]`.
const LEAVE: RateModel = RateModel {
    harmonics: 6,
    shared: false,
    strength: 1.0,
};

/// The fields of `PresenceCommonSettings` the forecast reads.
#[derive(Debug, Clone)]
pub struct PresenceForecastSettings {
    /// `history_days`.
    pub history_days: i64,
    /// `minimum_support_days`.
    pub minimum_support_days: i64,
    /// `allow_provisional_setback`.
    pub allow_provisional_setback: bool,
    /// `sample_max_age_seconds`.
    pub sample_max_age_seconds: i64,
    /// `occupancy_hold_seconds`.
    pub occupancy_hold_seconds: i64,
    /// `absence_delay_seconds`.
    pub absence_delay_seconds: i64,
    /// `local_correction_seconds`.
    pub local_correction_seconds: i64,
    /// `recency_half_life_days`.
    pub recency_half_life_days: f64,
    /// `minimum_bucket_coverage`.
    pub minimum_bucket_coverage: f64,
    /// `absence_probability_threshold`.
    pub absence_probability_threshold: f64,
    /// `absences`: validated `PresenceAbsence` instances.
    pub absences: Vec<Value>,
    /// `absence_return_hold_minutes`.
    pub absence_return_hold_minutes: i64,
}

fn valid_windows(
    value: &Value,
    _: &eos_pydantic::validate::Info,
) -> std::result::Result<Value, FnError> {
    let Value::List(windows) = value else {
        return Err(FnError::Value("Expected a list".into()));
    };
    for pair in windows {
        if let Value::Tuple(times) = pair {
            for time in times {
                let text = time
                    .as_str_like()
                    .ok_or_else(|| FnError::Value("Expected a clock time".into()))?;
                if time_fromisoformat(text)
                    .map_err(|e| FnError::Value(e.to_string()))?
                    .1
                {
                    return Err(FnError::Value(
                        "Presence ignore windows require local clock times without offsets.".into(),
                    ));
                }
            }
        }
    }
    Ok(value.clone())
}

/// Complete the date fields omitted by the provider settings at this base.
// WAITING (eos-providersettings): use its zone class once it includes ignore_windows.
pub fn presence_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let windows = Field::factory("list", || Value::List(Vec::new()))
            .examples(vec![Value::List(vec![Value::List(vec![
                Value::from("01:00"),
                Value::from("03:00"),
            ])])])
            .description(concat!(
                "Daily local-time windows (start, end) whose detections do not count as ",
                "presence, for example a robot vacuum that runs every night. Coverage is unchanged."
            ));
        let zone = settings_base_model(
            "PresenceZoneSettings",
            "akkudoktoreos.prediction.presence",
            "Bind any occupancy area to an existing typed EOS presence measurement.",
        )
        .config(Config {
            extra: Extra::Forbid,
            ..pydantic_base_config()
        })
        .field(
            "measurement_key",
            Type::Str,
            Field::required().min_length(1),
        )
        .field(
            "ignore_windows",
            Type::list(Type::Tuple(vec![Type::Str, Type::Str])),
            windows,
        )
        .field_validator(
            &["ignore_windows"],
            "_valid_windows",
            FieldValidatorFn::After(Arc::new(valid_windows)),
        )
        .build();
        presence_common_settings(&zone, presence_absence())
    })
}

impl PresenceForecastSettings {
    /// Read a validated settings model or validate its input dict with the provider schema.
    ///
    /// # Errors
    /// The validation error of the settings or an invalid field in a constructed instance.
    pub fn from_value(value: &Value) -> Result<Self> {
        let model = model_validate(presence_settings(), value, None).map_err(Error::from_model)?;
        Self::from_validated(&model)
    }

    fn from_validated(model: &Value) -> Result<Self> {
        let int = |name| match get(model, name) {
            Some(Value::Int(n)) => Ok(crate::saturating_i64(n)),
            _ => Err(Error::Type(format!("Expected integer {name}"))),
        };
        let float = |name| float_of(model, "PresenceCommonSettings", name);
        Ok(Self {
            history_days: int("history_days")?,
            minimum_support_days: int("minimum_support_days")?,
            allow_provisional_setback: matches!(
                get(model, "allow_provisional_setback"),
                Some(Value::Bool(true))
            ),
            sample_max_age_seconds: int("sample_max_age_seconds")?,
            occupancy_hold_seconds: int("occupancy_hold_seconds")?,
            absence_delay_seconds: int("absence_delay_seconds")?,
            local_correction_seconds: int("local_correction_seconds")?,
            recency_half_life_days: float("recency_half_life_days")?,
            minimum_bucket_coverage: float("minimum_bucket_coverage")?,
            absence_probability_threshold: float("absence_probability_threshold")?,
            absences: items_of(model, "PresenceCommonSettings", "absences")?.to_vec(),
            absence_return_hold_minutes: int("absence_return_hold_minutes")?,
        })
    }
}

/// A `PresenceCorrection`: the fields the forecast reads.
#[derive(Debug, Clone)]
pub struct Correction {
    /// `zone_id`.
    pub zone_id: String,
    /// `kind == "comfort"` (else `"away"`).
    pub comfort: bool,
    /// `issued_at`.
    pub issued_at: DateTime,
    /// `valid_until`.
    pub valid_until: DateTime,
}

impl Correction {
    /// Validate the correction before extracting its fields.
    ///
    /// # Errors
    /// The validation error of the lease.
    pub fn validate(value: &Value) -> Result<Self> {
        Self::from_instance(
            &model_validate(presence_correction(), value, None).map_err(Error::from_model)?,
        )
    }

    /// The fields of a validated `PresenceCorrection` instance.
    ///
    /// # Errors
    ///
    /// `TypeError` for a value that is no such instance.
    pub fn from_instance(instance: &Value) -> Result<Self> {
        let not_one = || Error::Type("a PresenceCorrection instance is required".to_owned());
        let text = |name: &str| match get(instance, name) {
            Some(Value::Str(text)) => Ok(text.clone()),
            _ => Err(not_one()),
        };
        let date = |name: &str| {
            get(instance, name)
                .and_then(as_datetime)
                .cloned()
                .ok_or_else(not_one)
        };
        Ok(Self {
            zone_id: text("zone_id")?,
            comfort: text("kind")? == "comfort",
            issued_at: date("issued_at")?,
            valid_until: date("valid_until")?,
        })
    }
}

/// A naive local clock time `(hour, minute, second, microsecond)`.
type Clock = (u32, u32, u32, u32);

/// `Time.fromisoformat(text)` (`datetime.time.fromisoformat`): the clock, and whether the
/// text carries an offset.
///
/// # Errors
///
/// `ValueError("Invalid isoformat string: ...")`, and the range errors of `time()`.
fn time_fromisoformat(text: &str) -> Result<(Clock, bool)> {
    // eos-time exposes the same ISO clock parser through datetime.fromisoformat.
    let body = text.strip_prefix('T').unwrap_or(text);
    let time = eos_time::isoformat::datetime_fromisoformat(&format!("2000-01-01T{body}")).map_err(
        |err| {
            if err.message.starts_with("Invalid isoformat string") {
                Error::value(format!("Invalid isoformat string: {}", pystr::repr(text)))
            } else {
                Error::from(err)
            }
        },
    )?;
    let n = &time.n;
    Ok((
        (n.hour, n.minute, n.second, n.microsecond),
        time.tz.is_some(),
    ))
}

/// `to_datetime(seconds, in_timezone="UTC")` of a float timestamp.
fn utc_from_float(seconds: f64) -> Result<DateTime> {
    match to_datetime(
        &Input::Float(seconds),
        &Input::None,
        &Input::Str("UTC".into()),
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(text) => Err(Error::Type(format!("to_datetime returned {text}"))),
    }
}

/// The local clock and weekday (Monday = 0) of an integral epoch second in `zone`.
fn local_at(seconds: i64, zone: &Tz) -> Result<(Clock, u32)> {
    let utc = DateTime::new(
        utc_from_timestamp(Num::Int(seconds))?,
        0,
        Some(tz::utc()),
        DtClass::Pendulum,
    );
    let local = convert(zone, &utc, false)?;
    let n = &local.n;
    Ok(((n.hour, n.minute, n.second, n.microsecond), n.weekday()))
}

/// `_local_clock(stamps, tz)`: the local time of day [h] of the middle of each slot and
/// whether it is a weekend.
fn local_clock(stamps: &[f64], zone: &Tz) -> Result<(Vec<f64>, Vec<bool>)> {
    let mut hours = Vec::with_capacity(stamps.len());
    let mut weekend = Vec::with_capacity(stamps.len());
    for stamp in stamps {
        let middle = stamp + SLOT / 2.0;
        if !middle.is_finite() || middle.fract() != 0.0 || middle.abs() > 1e12 {
            return Err(Error::value("slot times must be whole seconds"));
        }
        #[allow(clippy::cast_possible_truncation)]
        let ((hour, minute, second, _), day) = local_at(middle as i64, zone)?;
        hours.push(f64::from(hour) + f64::from(minute) / 60.0 + f64::from(second) / 3600.0);
        weekend.push(day >= 5);
    }
    Ok((hours, weekend))
}

/// `_basis(clock_h, weekend, harmonics, shared)`: the rows of Fourier features of the time
/// of day by day type, and their L2 penalty weights.
fn basis(clock: &[f64], weekend: &[bool], model: &RateModel) -> (Vec<Vec<f64>>, Vec<f64>) {
    let width = 1 + 2 * model.harmonics;
    let rows = clock
        .iter()
        .zip(weekend)
        .map(|(hour, &weekend)| {
            let theta = 2.0 * PI * hour / 24.0;
            let mut base = Vec::with_capacity(width);
            base.push(1.0);
            for k in 1..=model.harmonics {
                #[allow(clippy::cast_precision_loss)]
                let angle = k as f64 * theta;
                base.push(angle.cos());
                base.push(angle.sin());
            }
            let flag = if weekend { 1.0 } else { 0.0 };
            if model.shared {
                base.push(flag);
                base
            } else {
                let mut row: Vec<f64> = base.iter().map(|value| value * (1.0 - flag)).collect();
                row.extend(base.iter().map(|value| value * flag));
                row
            }
        })
        .collect();
    let penalty = if model.shared {
        let mut penalty = vec![1.0; width + 1];
        penalty[0] = 0.0;
        penalty[width] = 0.1;
        penalty
    } else {
        let mut penalty = vec![1.0; 2 * width];
        penalty[0] = 0.0;
        penalty[width] = 0.0;
        penalty
    };
    (rows, penalty)
}

/// `_logistic(z)`.
fn logistic(z: f64) -> f64 {
    1.0 / (1.0 + (-np::clip(z, -30.0, 30.0)).exp())
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// `_fit_logit(features, target, weight, strength, penalty)`: weighted maximum likelihood
/// with an L2 penalty by Newton steps (IRLS).
fn fit_logit(
    features: &[&Vec<f64>],
    target: &[f64],
    weight: &[f64],
    strength: f64,
    penalty: &[f64],
) -> Result<Vec<f64>> {
    let width = penalty.len();
    let ridge: Vec<f64> = penalty.iter().map(|p| strength * p + 1e-9).collect();
    let mut beta = vec![0.0; width];
    for _ in 0..40 {
        let p: Vec<f64> = features
            .iter()
            .map(|row| logistic(dot(row, &beta)))
            .collect();
        let mut gradient: Vec<f64> = ridge.iter().zip(&beta).map(|(r, b)| r * b).collect();
        let mut hessian = vec![vec![0.0; width]; width];
        for (index, row) in features.iter().enumerate() {
            let residual = weight[index] * (p[index] - target[index]);
            let curvature = weight[index] * p[index] * (1.0 - p[index]) + 1e-12;
            for i in 0..width {
                gradient[i] += row[i] * residual;
                let scaled = row[i] * curvature;
                for (entry, x) in hessian[i].iter_mut().zip(row.iter()) {
                    *entry += scaled * x;
                }
            }
        }
        for (i, r) in ridge.iter().enumerate() {
            hessian[i][i] += r;
        }
        let step = crate::solve::solve(hessian, gradient)?;
        for (b, s) in beta.iter_mut().zip(&step) {
            *b -= s;
        }
        let magnitudes: Vec<f64> = step.iter().map(|s| s.abs()).collect();
        if np::max(&magnitudes).is_some_and(|largest| largest < 1e-7) {
            break;
        }
    }
    Ok(beta)
}

/// `_markov_paths(slots, occupied, now=..., count=..., start=..., tz=..., half_life_days=...)`:
/// the occupancy probability from the current quarter hour on, from the state `start` (the
/// profile for `None`) and from the profile; `None` without a day of transitions.
#[allow(clippy::cast_precision_loss)]
fn markov_paths(
    slots: &[f64],
    occupied: &[f64],
    now: f64,
    count: usize,
    start: Option<f64>,
    zone: &Tz,
    half_life_days: f64,
) -> Result<Option<(Vec<f64>, Vec<f64>)>> {
    let rows: Vec<usize> = (1..slots.len())
        .filter(|&i| slots[i] - slots[i - 1] == SLOT)
        .collect();
    if rows.len() < 96 {
        return Ok(None);
    }
    // Sparse starts can span centuries even when there are only two of them.
    if count > 366 * 96 {
        return Err(Error::value("Presence forecast spans more than a year"));
    }
    let previous: Vec<f64> = rows.iter().map(|&i| occupied[i - 1]).collect();
    let current: Vec<f64> = rows.iter().map(|&i| occupied[i]).collect();
    let mut weight: Vec<f64> = rows
        .iter()
        .map(|&i| py::pow(2.0, -(now - slots[i]) / 86400.0 / half_life_days))
        .collect();
    let mean = np::mean(&weight);
    for value in &mut weight {
        *value /= mean;
    }
    let base = (now / SLOT).floor() * SLOT;
    let count = i64::try_from(count).map_err(|_| Error::value("Too many forecast steps"))?;
    let ahead: Vec<f64> = (-PROFILE_LEAD..count)
        .map(|k| base + SLOT * k as f64)
        .collect();
    let (clock, weekend) = local_clock(&ahead, zone)?;
    let past: Vec<f64> = rows.iter().map(|&i| slots[i]).collect();
    let (clock_past, weekend_past) = local_clock(&past, zone)?;
    let mut rates = Vec::with_capacity(2);
    for (model, entering) in [(&ENTER, true), (&LEAVE, false)] {
        let (features, penalty) = basis(&clock_past, &weekend_past, model);
        let keep: Vec<usize> = (0..rows.len())
            .filter(|&i| previous[i] == if entering { 0.0 } else { 1.0 })
            .collect();
        let chosen: Vec<&Vec<f64>> = keep.iter().map(|&i| &features[i]).collect();
        let target: Vec<f64> = keep
            .iter()
            .map(|&i| {
                if entering {
                    current[i]
                } else {
                    1.0 - current[i]
                }
            })
            .collect();
        let weights: Vec<f64> = keep.iter().map(|&i| weight[i]).collect();
        let beta = fit_logit(&chosen, &target, &weights, model.strength, &penalty)?;
        let (ahead_features, _) = basis(&clock, &weekend, model);
        rates.push(
            ahead_features
                .iter()
                .map(|row| logistic(dot(row, &beta)))
                .collect::<Vec<f64>>(),
        );
    }
    let (enter, leave) = (&rates[0], &rates[1]);
    let lead = usize::try_from(PROFILE_LEAD).unwrap_or(0);
    let walk = |first: f64, begin: usize| -> Vec<f64> {
        let mut path = vec![0.0; enter.len()];
        path[begin] = first;
        for k in begin + 1..enter.len() {
            path[k] = path[k - 1] * (1.0 - leave[k]) + (1.0 - path[k - 1]) * enter[k];
        }
        path.split_off(lead)
    };
    // The profile is the chain run in from the stationary share of a slot two days earlier.
    let profile = walk(enter[0] / (enter[0] + leave[0]), 0);
    let path = match start {
        None => profile.clone(),
        Some(first) => walk(first, lead),
    };
    Ok(Some((path, profile)))
}

/// `_valid(sample)`: measured, and 0 or 1.
fn valid(sample: &MeasurementSample) -> bool {
    sample.quality.status == SampleStatus::Measured
        && matches!(sample.value, Some(value) if value == 0.0 || value == 1.0)
}

/// The sensor state of `_sensor_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sensor {
    Present,
    Absent,
    Unknown,
}

/// `(a - b).total_seconds()` of two aware date-times.
fn seconds_between(a: &DateTime, b: &DateTime) -> Result<f64> {
    Ok(a.sub_dt(b)?.total_seconds())
}

/// State of an ordered scan. Keep the last reading open until the next distinct
/// timestamp, so a replacement (even an invalidation) wins before it contributes.
#[derive(Default)]
struct Quarters {
    pending: Option<(f64, MeasurementSample)>,
    occurrences: BTreeMap<i64, (f64, f64)>,
    last_detection: Option<f64>,
    absent_since: Option<f64>,
    has_valid: bool,
}

impl Quarters {
    fn push(
        &mut self,
        stamp: f64,
        sample: &MeasurementSample,
        now: f64,
        settings: &PresenceForecastSettings,
        seen: &dyn Fn(&MeasurementSample) -> Result<bool>,
    ) -> Result<()> {
        if let Some((previous, _)) = &self.pending {
            if stamp < *previous {
                return Err(Error::value("Presence history is not in timestamp order"));
            }
            if stamp > *previous {
                self.close(Some(stamp), now, settings, seen)?;
            }
        }
        self.pending = Some((stamp, sample.clone()));
        Ok(())
    }

    /// Credit only valid covered seconds. An invalid sample breaks the absence
    /// chain but does not cancel a detection still inside its hold time.
    #[allow(clippy::cast_precision_loss)]
    fn close(
        &mut self,
        next: Option<f64>,
        now: f64,
        settings: &PresenceForecastSettings,
        seen: &dyn Fn(&MeasurementSample) -> Result<bool>,
    ) -> Result<()> {
        let Some((stamp, sample)) = &self.pending else {
            return Ok(());
        };
        if !valid(sample) {
            self.absent_since = None;
            return Ok(());
        }
        self.has_valid = true;
        let age = settings.sample_max_age_seconds as f64;
        let end = py::min(*stamp + age, next.unwrap_or(now));
        let detected = seen(sample)?;
        if detected {
            self.last_detection = Some(*stamp);
            self.absent_since = None;
        } else {
            self.absent_since.get_or_insert(*stamp);
        }
        // Only a gap between readings resets the chain. For the final reading
        // Python checks freshness with datetime subtraction in sensor().
        if next.is_some_and(|at| at - stamp > age) {
            self.absent_since = None;
        }
        let held_until = if detected && settings.occupancy_hold_seconds == 0 {
            end
        } else {
            self.last_detection.map_or(f64::NEG_INFINITY, |at| {
                at + settings.occupancy_hold_seconds as f64
            })
        };
        let mut cursor = *stamp;
        while cursor < end {
            #[allow(clippy::cast_possible_truncation)]
            let bucket = (cursor / SLOT).floor() as i64 * SLOT_SECONDS;
            let bucket_end = (bucket + SLOT_SECONDS) as f64;
            let right = py::min(end, bucket_end);
            if bucket_end <= now {
                let entry = self.occurrences.entry(bucket).or_default();
                entry.0 += right - cursor;
                entry.1 += py::max(0.0, py::min(right, held_until) - cursor);
            }
            cursor = right;
        }
        Ok(())
    }

    /// `_sensor_state` always examines the latest valid, fresh reading, even
    /// when its age exceeds the hold. Older detections obey the hold cutoff.
    fn sensor(
        &self,
        now: &DateTime,
        now_epoch: f64,
        settings: &PresenceForecastSettings,
    ) -> Result<(Sensor, bool)> {
        let Some((stamp, latest)) = &self.pending else {
            return Ok((Sensor::Unknown, false));
        };
        if seconds_between(now, &latest.date_time)? > settings.sample_max_age_seconds as f64
            || !valid(latest)
        {
            return Ok((Sensor::Unknown, false));
        }
        let sensor = if self.last_detection.is_some_and(|at| {
            at == *stamp || now_epoch - at <= settings.occupancy_hold_seconds as f64
        }) {
            Sensor::Present
        } else if self
            .absent_since
            .is_some_and(|since| now_epoch - since >= settings.absence_delay_seconds as f64)
        {
            Sensor::Absent
        } else {
            Sensor::Unknown
        };
        Ok((sensor, true))
    }
}

/// Area-level evidence from a completed forecast. No raw readings are retained.
#[derive(Debug, Clone, Copy)]
pub struct PresenceDiagnostics {
    /// At least one measured binary value in the history window.
    pub has_valid: bool,
    /// The latest reading is valid and within the configured maximum age.
    pub fresh: bool,
    /// Too few supported days or adjacent quarters for a reliable profile.
    pub insufficient: bool,
}

/// `value.tzinfo is None or value.utcoffset() is None`.
fn naive(value: &DateTime) -> Result<bool> {
    Ok(value.tz.is_none() || value.utcoffset()?.is_none())
}

/// The source of a `PresenceEstimate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Unknown,
    History,
    SensorPresent,
    SensorAbsent,
    ManualComfort,
    ManualAway,
    ReportedAbsence,
    ReportedReturn,
}

impl Source {
    fn text(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::History => "history",
            Self::SensorPresent => "sensor_present",
            Self::SensorAbsent => "sensor_absent",
            Self::ManualComfort => "manual_comfort",
            Self::ManualAway => "manual_away",
            Self::ReportedAbsence => "reported_absence",
            Self::ReportedReturn => "reported_return",
        }
    }
}

/// The optional arguments of [`forecast_presence`].
#[derive(Debug, Clone, Default)]
pub struct ForecastOptions<'a> {
    /// `correction`.
    pub correction: Option<&'a Correction>,
    /// `absences`: `PresenceAbsence` instances; `None` for those of the settings.
    pub absences: Option<&'a [Value]>,
    /// `ignore_windows`: daily local clock windows `(start, end)` as ISO texts.
    pub ignore_windows: &'a [(String, String)],
    /// `first_interval_end`.
    pub first_interval_end: Option<&'a DateTime>,
}

/// `to_datetime(value.timestamp(), in_timezone="UTC")`.
fn in_utc(value: &DateTime) -> Result<DateTime> {
    utc_from_float(value.timestamp()?)
}

fn quarter_hour() -> Units {
    Units {
        seconds: Num::Int(SLOT_SECONDS),
        ..Units::default()
    }
}

/// `forecast_presence(samples, measurement_key=..., now=..., starts=..., timezone_name=...,
/// settings=..., correction=..., absences=..., ignore_windows=..., first_interval_end=...)`:
/// local weekday patterns fitted on the past samples, with the near future corrected by the
/// sensor, the reported absences and a manual correction. Returns `PresenceEstimate`
/// instances.
///
/// # Errors
///
/// The `ValueError`s of the reference for a naive or non prospective time, unordered
/// intervals or a first interval end out of range; the errors of the time zone, of a
/// reported absence and of an ignore window; the `ValidationError` of an estimate.
pub fn forecast_presence(
    samples: &[MeasurementSample],
    measurement_key: &str,
    now: &DateTime,
    starts: &[DateTime],
    timezone_name: &str,
    settings: &PresenceForecastSettings,
    options: &ForecastOptions<'_>,
) -> Result<Vec<Value>> {
    forecast_from_history(
        History::Samples(samples),
        measurement_key,
        now,
        starts,
        timezone_name,
        settings,
        options,
    )
    .map(|(estimates, _)| estimates)
}

/// The slice API also accepts unordered samples from callers outside the store.
fn visit_sorted(
    samples: &[MeasurementSample],
    key: &str,
    cutoff: f64,
    now: f64,
    mut visit: impl FnMut(&MeasurementSample) -> Result<()>,
) -> Result<()> {
    if samples.len() > 8_000_000 {
        return Err(Error::value(
            "Presence history exceeds the supported bounds",
        ));
    }
    let mut by_time = BTreeMap::new();
    for sample in samples.iter().filter(|s| s.key == key) {
        let stamp = sample.date_time.timestamp()?;
        if cutoff <= stamp && stamp <= now {
            by_time.insert(ordered(stamp), sample);
        }
    }
    for sample in by_time.into_values() {
        visit(sample)?;
    }
    Ok(())
}

fn history_start(now: &DateTime, settings: &PresenceForecastSettings) -> Result<DateTime> {
    // Pendulum subtracts a Duration by elapsed seconds, even for whole days.
    Ok(now.subtract(&Units {
        seconds: Num::Int(settings.history_days * 86400),
        ..Default::default()
    })?)
}

fn quiet_windows(windows: &[(String, String)]) -> Result<Vec<(Clock, Clock, bool)>> {
    windows
        .iter()
        .map(|(a, b)| -> Result<(Clock, Clock, bool)> {
            let (a, aware_a) = time_fromisoformat(a)?;
            let (b, aware_b) = time_fromisoformat(b)?;
            Ok((a, b, aware_a || aware_b))
        })
        .collect()
}

fn seen(sample: &MeasurementSample, zone: &Tz, quiet: &[(Clock, Clock, bool)]) -> Result<bool> {
    if sample.value != Some(1.0) {
        return Ok(false);
    }
    if quiet.is_empty() {
        return Ok(true);
    }
    let local = convert(zone, &sample.date_time, false)?;
    let n = &local.n;
    let clock = (n.hour, n.minute, n.second, n.microsecond);
    for (a, b, aware) in quiet {
        if *aware {
            return Err(Error::Type(
                "can't compare offset-naive and offset-aware times".to_owned(),
            ));
        }
        let inside = if a < b {
            *a <= clock && clock < *b
        } else {
            clock >= *a || clock < *b
        };
        if inside {
            return Ok(false);
        }
    }
    Ok(true)
}

enum History<'a> {
    Samples(&'a [MeasurementSample]),
    Observed(&'a Quarters),
}

#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
fn forecast_from_history(
    history: History<'_>,
    measurement_key: &str,
    now: &DateTime,
    starts: &[DateTime],
    timezone_name: &str,
    settings: &PresenceForecastSettings,
    options: &ForecastOptions<'_>,
) -> Result<(Vec<Value>, PresenceDiagnostics)> {
    if naive(now)? {
        return Err(Error::value(
            "Presence forecast requires an aware issue time",
        ));
    }
    if starts.len() > MAX_STARTS || starts.iter().map(naive).any(|n| n.unwrap_or(true)) {
        return Err(Error::value(
            "Presence forecast requires at most 288 prospective aware intervals",
        ));
    }
    let now = in_utc(now)?;
    let starts = starts.iter().map(in_utc).collect::<Result<Vec<_>>>()?;
    let mut previous: Option<&DateTime> = None;
    for start in &starts {
        if start.py_cmp(&now)?.is_lt() {
            return Err(Error::value(
                "Presence forecast requires prospective intervals",
            ));
        }
        if let Some(previous) = previous
            && start.py_cmp(previous)?.is_le()
        {
            return Err(Error::value(
                "Presence forecast intervals must be ordered and unique",
            ));
        }
        previous = Some(start);
    }
    let mut partial_end = None;
    if let Some(end) = options.first_interval_end {
        if naive(end)? {
            return Err(Error::value(
                "The first presence interval end must carry a time zone",
            ));
        }
        let end = in_utc(end)?;
        let refused = match starts.first() {
            None => true,
            Some(first) => {
                !(first.py_cmp(&end)?.is_lt() && end.py_cmp(&first.add(&quarter_hour())?)?.is_le())
                    || starts
                        .get(1)
                        .map(|second| end.py_cmp(second))
                        .transpose()?
                        .is_some_and(std::cmp::Ordering::is_gt)
            }
        };
        if refused {
            return Err(Error::value(
                "The first presence interval must be positive and at most a quarter-hour",
            ));
        }
        partial_end = Some(end);
    }
    if !(7..=89).contains(&settings.history_days)
        || !(1..=3600).contains(&settings.sample_max_age_seconds)
        || options.ignore_windows.len() > 256
        || options.absences.unwrap_or(&settings.absences).len() > 1024
    {
        return Err(Error::value(
            "Presence history exceeds the supported bounds",
        ));
    }
    let zone = pendulum_timezone(timezone_name)?;
    // Validate daily windows before resolving reported absences, as in Python.
    // Store-backed forecasts have already parsed them during the scan.
    let quiet = match history {
        History::Samples(_) => quiet_windows(options.ignore_windows)?,
        History::Observed(_) => Vec::new(),
    };
    // Reported absences as (start, end|None) epoch seconds.
    let windows = options
        .absences
        .unwrap_or(&settings.absences)
        .iter()
        .map(|absence| resolve(absence, timezone_name))
        .collect::<Result<Vec<_>>>()?;
    let hold = settings.absence_return_hold_minutes as f64 * 60.0;
    let now_epoch = now.timestamp()?;
    let mut buckets = Quarters::default();
    let quarters = match history {
        History::Observed(quarters) => quarters,
        History::Samples(samples) => {
            let detected = |sample: &MeasurementSample| seen(sample, &zone, &quiet);
            let cutoff = history_start(&now, settings)?.timestamp()?;
            visit_sorted(samples, measurement_key, cutoff, now_epoch, |sample| {
                buckets.push(
                    sample.date_time.timestamp()?,
                    sample,
                    now_epoch,
                    settings,
                    &detected,
                )
            })?;
            buckets.close(None, now_epoch, settings, &detected)?;
            &buckets
        }
    };
    let (sensor, fresh) = quarters.sensor(&now, now_epoch, settings)?;
    let occurrences = &quarters.occurrences;
    let hold_seconds = settings.occupancy_hold_seconds as f64;
    // Only observed quarter hours teach, and not those of a reported absence.
    let known: Vec<i64> = occurrences
        .iter()
        .filter(|(stamp, (covered, _))| {
            let stamp = **stamp as f64;
            covered / SLOT >= settings.minimum_bucket_coverage
                && !windows
                    .iter()
                    .any(|(a, b)| *a < stamp + SLOT && b.is_none_or(|b| stamp < b))
        })
        .map(|(stamp, _)| *stamp)
        .collect();
    let slots: Vec<f64> = known.iter().map(|stamp| *stamp as f64).collect();
    let state: Vec<f64> = known
        .iter()
        .map(|stamp| {
            let held = occurrences.get(stamp).map_or(0.0, |(_, held)| *held);
            if held / SLOT >= OCCUPIED_SHARE {
                1.0
            } else {
                0.0
            }
        })
        .collect();
    let days = known.len() as f64 / 96.0;
    let provisional = days < settings.minimum_support_days as f64;
    #[allow(clippy::cast_possible_truncation)]
    let quarter = (now_epoch / SLOT).floor() as i64 * SLOT_SECONDS;
    let count = match starts.last() {
        None => 0,
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(last) => {
            (((last.timestamp()? - quarter as f64) / SLOT).floor() as i64 + 1).max(0) as usize
        }
    };
    let mut paths = None;
    if days >= 1.0 && count > 0 {
        let start = match sensor {
            Sensor::Present => Some(1.0),
            Sensor::Absent => Some(0.0),
            Sensor::Unknown => None,
        };
        paths = markov_paths(
            &slots,
            &state,
            now_epoch,
            count,
            start,
            &zone,
            settings.recency_half_life_days,
        )?;
    }
    let local_correction = settings.local_correction_seconds as f64;
    let mut output = Vec::with_capacity(starts.len());
    for (index, start) in starts.iter().enumerate() {
        let interval_end = match (&partial_end, index) {
            (Some(end), 0) => end.clone(),
            _ => start.add(&quarter_hour())?,
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let k = ((start.timestamp()? - quarter as f64) / SLOT).floor() as usize;
        let mut probability = paths.as_ref().and_then(|(path, _)| path.get(k).copied());
        let historical = paths
            .as_ref()
            .and_then(|(_, profile)| profile.get(k).copied());
        let mut source = if probability.is_none() {
            Source::Unknown
        } else {
            Source::History
        };
        let ahead = seconds_between(start, &now)?;
        if ahead < local_correction {
            match sensor {
                Sensor::Present => {
                    let held = ahead <= hold_seconds;
                    if probability.is_none() || held {
                        probability = Some(1.0);
                    }
                    source = Source::SensorPresent;
                }
                Sensor::Absent if probability.is_some() => source = Source::SensorAbsent,
                Sensor::Unknown => source = Source::Unknown,
                Sensor::Absent => {}
            }
        }
        let mut require_comfort = probability.is_none_or(|p| {
            source == Source::Unknown
                || p > settings.absence_probability_threshold
                || (provisional && !settings.allow_provisional_setback)
        });
        let mut upper = probability;
        if !windows.is_empty() {
            let (first, last) = (start.timestamp()?, interval_end.timestamp()?);
            if windows
                .iter()
                .any(|(a, b)| *a <= first && b.is_none_or(|b| last <= b))
            {
                if source != Source::SensorPresent {
                    (probability, upper, source, require_comfort) =
                        (Some(0.0), Some(0.0), Source::ReportedAbsence, false);
                }
            } else if windows.iter().any(|(_, b)| {
                b.is_some_and(|b| (first < b && b < last) || (b <= first && first < b + hold))
            }) {
                (probability, upper, source, require_comfort) =
                    (Some(1.0), Some(1.0), Source::ReportedReturn, true);
            }
        }
        if let Some(correction) = options.correction
            && correction.issued_at.py_cmp(&now)?.is_le()
            && now.py_cmp(&correction.valid_until)?.is_lt()
            && start.py_cmp(&correction.issued_at)?.is_ge()
            && interval_end.py_cmp(&correction.valid_until)?.is_le()
        {
            if correction.comfort {
                (probability, upper, source, require_comfort) =
                    (Some(1.0), Some(1.0), Source::ManualComfort, true);
            } else if sensor != Sensor::Present && ahead >= 0.0 {
                (probability, upper, source, require_comfort) =
                    (Some(0.0), Some(0.0), Source::ManualAway, false);
            }
        }
        let number = |value: Option<f64>| value.map_or(Value::None, Value::Float);
        #[allow(clippy::cast_possible_truncation)]
        let support_days = days.trunc() as i64;
        let fields = str_dict(vec![
            ("date_time", from_datetime(start.clone())),
            ("probability", number(probability)),
            ("historical_probability", number(historical)),
            ("probability_upper", number(upper)),
            ("support_days", Value::from(support_days)),
            ("history_is_provisional", Value::Bool(provisional)),
            ("require_comfort", Value::Bool(require_comfort)),
            ("source", Value::from(source.text())),
        ]);
        output.push(model_validate(presence_estimate(), &fields, None).map_err(Error::from_model)?);
    }
    Ok((
        output,
        PresenceDiagnostics {
            has_valid: quarters.has_valid,
            fresh,
            insufficient: provisional || (count > 0 && paths.is_none()),
        },
    ))
}

/// A key that orders finite floats as numbers and treats `0.0` and `-0.0` as one.
fn ordered(value: f64) -> u64 {
    let value = if value == 0.0 { 0.0 } else { value };
    let bits = value.to_bits();
    if bits >> 63 == 1 {
        !bits
    } else {
        bits | (1 << 63)
    }
}

/// Validate an absence supplied separately from the settings.
///
/// # Errors
/// The validation error of the reported interval.
pub fn validate_absence(value: &Value) -> Result<Value> {
    model_validate(presence_absence(), value, None).map_err(Error::from_model)
}

/// PresenceHistory.provider_id().
pub const PROVIDER_ID: &str = "PresenceHistory";
const CHANNELS: [&str; 5] = [
    "probability",
    "baseline",
    "upper",
    "comfort",
    "support_days",
];

struct Binding {
    zone: String,
    measurement_key: String,
    ignore_windows: Vec<(String, String)>,
}

/// The forecast settings and bindings in configuration order.
pub struct PresenceSettings {
    selected: bool,
    bindings: Vec<Binding>,
    forecast: PresenceForecastSettings,
}

impl PresenceSettings {
    /// Validate PresenceCommonSettings and preserve the insertion order of its zones.
    ///
    /// # Errors
    /// Invalid settings or too many areas for one update.
    pub fn validate(value: &Value) -> Result<Self> {
        let model = model_validate(presence_settings(), value, None).map_err(Error::from_model)?;
        let Some(Value::Dict(zones)) = get(&model, "zones") else {
            return Err(Error::Type("Expected presence zones".into()));
        };
        if zones.len() > 256 {
            return Err(Error::value("Too many presence areas"));
        }
        let text = |v: &Value| {
            v.as_str_like()
                .map(str::to_owned)
                .ok_or_else(|| Error::Type("Expected presence text".into()))
        };
        let mut bindings = Vec::new();
        for (area, binding) in zones.iter() {
            let zone = text(area)?;
            let measurement_key =
                crate::fields::str_of(binding, "PresenceZoneSettings", "measurement_key")?;
            let windows = items_of(binding, "PresenceZoneSettings", "ignore_windows")?;
            if zone.len() > 1024 || windows.len() > 256 {
                return Err(Error::value(
                    "Presence binding exceeds the supported bounds",
                ));
            }
            let mut ignore_windows = Vec::new();
            for pair in windows {
                let Value::Tuple(times) = pair else {
                    return Err(Error::Type("Expected an ignore window".into()));
                };
                let [a, b] = times.as_slice() else {
                    return Err(Error::Type("Expected two local times".into()));
                };
                ignore_windows.push((text(a)?, text(b)?));
            }
            bindings.push(Binding {
                zone,
                measurement_key,
                ignore_windows,
            });
        }
        Ok(Self {
            selected: matches!(get(&model,"provider"),Some(Value::Str(id)) if id==PROVIDER_ID),
            bindings,
            forecast: PresenceForecastSettings::from_validated(&model)?,
        })
    }

    /// PresenceHistory.enabled().
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.selected
    }

    /// Record names depend only on zone IDs, even if a forecast cannot run.
    pub fn keys_for_zone(zone: &str) -> [String; 5] {
        CHANNELS.map(|q| format!("presence_{q}_{zone}"))
    }

    /// PresenceDataRecord.configured_data_keys().
    #[must_use]
    pub fn configured_data_keys(&self) -> Vec<String> {
        self.bindings
            .iter()
            .flat_map(|b| Self::keys_for_zone(&b.zone))
            .collect()
    }
}

/// Measurement.get_samples(key, start, end), over the caller's measurement vectors.
pub type HistoryReader<'a> =
    dyn Fn(&str, &DateTime, &DateTime) -> Result<&'a [MeasurementSample]> + 'a;

/// The area index within the batch and its next reading or terminal read error.
pub type SampleVisitor<'a> = dyn FnMut(usize, Result<&MeasurementSample>) + 'a;

/// Ordered measurements from the live store or a caller's in-memory history.
pub trait HistorySource {
    /// How many areas can be scanned together, subject to a provider memory limit.
    fn batch_size(&self) -> usize {
        1
    }

    /// Visit each key in timestamp order. In a multi-area batch deliver
    /// area-specific errors via the visitor so preceding areas still publish
    /// in configuration order. A single-key source can return its error directly.
    ///
    /// # Errors
    /// A failed store read aborts this scan.
    fn visit(
        &self,
        keys: &[&str],
        from: &DateTime,
        until: &DateTime,
        visit: &mut SampleVisitor<'_>,
    ) -> Result<()>;
}

impl<'a, F> HistorySource for F
where
    F: Fn(&str, &DateTime, &DateTime) -> Result<&'a [MeasurementSample]> + ?Sized,
{
    fn visit(
        &self,
        keys: &[&str],
        from: &DateTime,
        until: &DateTime,
        visit: &mut SampleVisitor<'_>,
    ) -> Result<()> {
        for (i, key) in keys.iter().enumerate() {
            visit_sorted(
                self(key, from, until)?,
                key,
                from.timestamp()?,
                until.timestamp()?,
                |sample| {
                    visit(i, Ok(sample));
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
}

/// External inputs to PresenceHistory. The issue time comes from the eos-time context.
/// This provider never uses HTTP.
pub struct PresenceHistoryInputs<'a, Reader: ?Sized = HistoryReader<'a>> {
    /// The validated settings for this invocation.
    pub settings: &'a PresenceSettings,
    /// General timezone, falling back to UTC.
    pub timezone: Option<&'a str>,
    /// Grid anchor and prediction horizon.
    pub ems_start_datetime: &'a DateTime,
    /// Prediction hours, before the 288-slot cap.
    pub hours: Option<f64>,
    /// Source of measured history.
    pub get_samples: &'a Reader,
    /// Store location and services for the first access.
    pub fs: &'a Fs,
    /// General data folder.
    pub data_folder: &'a PyPath,
    /// UUID generator and logger of the absence store.
    pub store_io: &'a dyn Fn() -> StoreIo,
}

impl<Reader: ?Sized> PresenceHistoryInputs<'_, Reader> {
    fn zone(&self) -> &str {
        self.timezone.filter(|s| !s.is_empty()).unwrap_or("UTC")
    }
}

// A store row may contain readings for many areas. Decode it once per bounded
// group, even when two bindings use the same channel with different quiet hours.
fn read_areas(
    inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
    bindings: &[Binding],
    now: &DateTime,
) -> Result<Vec<Result<Quarters>>> {
    let settings = &inputs.settings.forecast;
    let from = history_start(now, settings)?;
    let until = now.add(&Units {
        seconds: Num::Int(1),
        ..Default::default()
    })?;
    let cutoff = from.timestamp()?;
    let epoch = now.timestamp()?;
    let zone = pendulum_timezone(inputs.zone())?;
    let keys: Vec<_> = bindings
        .iter()
        .map(|b| b.measurement_key.as_str())
        .collect();
    let mut areas: Vec<_> = bindings
        .iter()
        .map(|b| quiet_windows(&b.ignore_windows).map(|windows| (windows, Quarters::default())))
        .collect();
    inputs
        .get_samples
        .visit(&keys, &from, &until, &mut |i, reading| {
            let Some(area) = areas.get_mut(i) else {
                return;
            };
            let Ok((windows, quarters)) = area else {
                return;
            };
            let result = reading.and_then(|sample| {
                let stamp = sample.date_time.timestamp()?;
                if sample.key == keys[i] && cutoff <= stamp && stamp <= epoch {
                    quarters.push(stamp, sample, epoch, settings, &|s| seen(s, &zone, windows))?;
                }
                Ok(())
            });
            if let Err(error) = result {
                *area = Err(error);
            }
        })?;
    Ok(areas
        .into_iter()
        .map(|area| {
            let (windows, mut quarters) = area?;
            quarters.close(None, epoch, settings, &|s| seen(s, &zone, &windows))?;
            Ok(quarters)
        })
        .collect())
}

/// The thermal caller's arguments to PresenceHistory.forecast_zone().
pub struct ZoneRequest<'a> {
    /// Presence area.
    pub zone: &'a str,
    /// Issue time.
    pub now: &'a DateTime,
    /// Prospective interval starts.
    pub starts: &'a [DateTime],
    /// End of a shortened first interval.
    pub first_interval_end: Option<&'a DateTime>,
    /// Publish the results through update_value.
    pub publish: bool,
    /// Additional validated absence models.
    pub absences: &'a [Value],
}

/// The arguments of DataSequence.update_value, including null probabilities.
// WAITING (eos-data): eos-data depends directly on eos-thermal and also through
// eos-measurement. Forward each write in order until the cycle is removed.
pub type WriteRecord<'a> = dyn FnMut(&DateTime, Vec<(String, Value)>) -> Result<()> + 'a;

/// State retained across updates, including the first store's location and retention.
#[derive(Default)]
pub struct PresenceHistory {
    corrections: BTreeMap<String, Correction>,
    store: Option<AbsenceStore>,
    /// UTC issue time of the last publication.
    pub update_datetime: Option<DateTime>,
}

impl PresenceHistory {
    /// PresenceHistory.absence_store(), shared by planning and runtime reports.
    ///
    /// # Errors
    /// Unknown installation time zone.
    pub fn absence_store(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
    ) -> Result<&AbsenceStore> {
        if self.store.is_none() {
            self.store = Some(AbsenceStore::new(
                inputs.fs.clone(),
                inputs.data_folder.join("presence-absences.json").as_bytes(),
                inputs.zone(),
                inputs.settings.forecast.history_days,
                (inputs.store_io)(),
            )?);
        }
        self.store
            .as_ref()
            .ok_or_else(|| Error::value("Missing absence store"))
    }

    /// Currently opened store, if a zone or the runtime API has accessed it.
    #[must_use]
    pub fn opened_store(&self) -> Option<&AbsenceStore> {
        self.store.as_ref()
    }

    /// PresenceHistory.set_correction(). A new lease replaces the previous one.
    ///
    /// # Errors
    /// Unknown area.
    pub fn set_correction(
        &mut self,
        settings: &PresenceSettings,
        correction: Correction,
    ) -> Result<()> {
        if !settings
            .bindings
            .iter()
            .any(|b| b.zone == correction.zone_id)
        {
            return Err(Error::value("Unknown presence area"));
        }
        self.corrections
            .insert(correction.zone_id.clone(), correction);
        Ok(())
    }

    /// PresenceHistory.forecast_zone(), shared by thermal planning and provider updates.
    ///
    /// # Errors
    /// Unknown zone, history or store error, invalid intervals or publication failure.
    pub fn forecast_zone(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
        request: &ZoneRequest<'_>,
        write: &mut WriteRecord<'_>,
    ) -> Result<Vec<Value>> {
        self.forecast_zone_with_diagnostics(inputs, request, write)
            .map(|(rows, _)| rows)
    }

    /// Forecast one area and return evidence for the observation used by this run.
    ///
    /// # Errors
    /// The same errors as [Self::forecast_zone].
    pub fn forecast_zone_with_diagnostics(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
        request: &ZoneRequest<'_>,
        write: &mut WriteRecord<'_>,
    ) -> Result<(Vec<Value>, PresenceDiagnostics)> {
        let zone = request.zone;
        let binding = inputs
            .settings
            .bindings
            .iter()
            .find(|b| b.zone == zone)
            .ok_or_else(|| Error::Other {
                class: "KeyError",
                message: pystr::repr(zone),
            })?;
        let quarters = read_areas(inputs, std::slice::from_ref(binding), request.now)?
            .pop()
            .ok_or_else(|| Error::value("Missing presence area"))??;
        self.forecast_observed(inputs, request, write, binding, &quarters)
    }

    fn forecast_observed(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
        request: &ZoneRequest<'_>,
        write: &mut WriteRecord<'_>,
        binding: &Binding,
        quarters: &Quarters,
    ) -> Result<(Vec<Value>, PresenceDiagnostics)> {
        let zone = request.zone;
        let settings = &inputs.settings.forecast;
        let now = request.now;
        let stored = self.absence_store(inputs)?.planning_absences()?;
        let mut absences = Vec::new();
        for item in settings
            .absences
            .iter()
            .chain(&stored)
            .chain(request.absences)
        {
            let ids = items_of(item, "PresenceAbsence", "zone_ids")?;
            if ids.is_empty() || ids.iter().any(|id| id.as_str_like() == Some(zone)) {
                if absences.len() >= 1024 {
                    return Err(Error::value("Too many presence absences"));
                }
                absences.push(item.clone());
            }
        }
        let options = ForecastOptions {
            correction: self.corrections.get(zone),
            absences: Some(&absences),
            ignore_windows: &binding.ignore_windows,
            first_interval_end: request.first_interval_end,
        };
        let (estimates, diagnostics) = forecast_from_history(
            History::Observed(quarters),
            &binding.measurement_key,
            now,
            request.starts,
            inputs.zone(),
            settings,
            &options,
        )?;
        if request.publish {
            for estimate in &estimates {
                let column =
                    |name| crate::fields::optional_float_of(estimate, "PresenceEstimate", name);
                let values = [
                    column("probability")?,
                    column("historical_probability")?,
                    column("probability_upper")?,
                    column("require_comfort")?,
                    column("support_days")?,
                ];
                let at = crate::fields::datetime_of(estimate, "PresenceEstimate", "date_time")?;
                let fields = CHANNELS
                    .into_iter()
                    .zip(values)
                    .map(|(channel, value)| {
                        (
                            format!("presence_{channel}_{zone}"),
                            value.map_or(Value::None, Value::Float),
                        )
                    })
                    .collect();
                write(&at, fields)?;
            }
            self.update_datetime = Some(instant(now)?);
        }
        Ok((estimates, diagnostics))
    }

    /// PresenceHistory._update_data(). The reference ignores force_update.
    ///
    /// # Errors
    /// The date and zone errors of forecast_zone, or a failed read or write.
    // WAITING (eos-data provider)
    pub fn update(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
        write: &mut WriteRecord<'_>,
    ) -> Result<()> {
        self.update_with_diagnostics(inputs, write).map(drop)
    }

    /// Publish all areas in order, returning diagnostics only on full success.
    ///
    /// # Errors
    /// The same errors as [Self::update].
    pub fn update_with_diagnostics(
        &mut self,
        inputs: &PresenceHistoryInputs<'_, impl HistorySource + ?Sized>,
        write: &mut WriteRecord<'_>,
    ) -> Result<Vec<(String, PresenceDiagnostics)>> {
        let now = clock_now()?;
        let start = (py::max(now.timestamp()?, inputs.ems_start_datetime.timestamp()?) / SLOT)
            .ceil()
            * SLOT;
        let hours = inputs.hours.unwrap_or(0.0);
        if !hours.is_finite() {
            return Err(Error::value("Invalid prediction hours"));
        }
        let count = py::min(288.0, py::max(0.0, (hours * 4.0).ceil()));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let starts = (0..count as u32)
            .map(|i| utc_from_float(start + f64::from(i) * SLOT))
            .collect::<Result<Vec<_>>>()?;
        let mut diagnostics = Vec::new();
        let batch = inputs.get_samples.batch_size().clamp(1, 32);
        for bindings in inputs.settings.bindings.chunks(batch) {
            let histories = read_areas(inputs, bindings, &now)?;
            for (binding, quarters) in bindings.iter().zip(histories) {
                let (_, evidence) = self.forecast_observed(
                    inputs,
                    &ZoneRequest {
                        zone: &binding.zone,
                        now: &now,
                        starts: &starts,
                        first_interval_end: None,
                        publish: true,
                        absences: &[],
                    },
                    write,
                    binding,
                    &quarters?,
                )?;
                diagnostics.push((binding.zone.clone(), evidence));
            }
        }
        self.update_datetime = Some(now);
        Ok(diagnostics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_pydantic::serialize::{DumpOptions, model_dump_json};
    use eos_pydantic::value::Dict;

    fn sample(second: i64, value: f64) -> Result<MeasurementSample> {
        Ok(MeasurementSample {
            key: "motion".into(),
            date_time: DateTime::new(
                utc_from_timestamp(Num::Int(second))?,
                0,
                Some(tz::utc()),
                DtClass::Pendulum,
            ),
            value: Some(value),
            quality: Default::default(),
        })
    }

    #[test]
    fn one_second_readings_match_equivalent_quarters_beyond_a_million() -> Result<()> {
        let mut settings = PresenceForecastSettings::from_value(&Value::Dict(Dict::new()))?;
        settings.sample_max_age_seconds = 900;
        settings.occupancy_hold_seconds = 0;
        let now = sample(0, 0.)?.date_time;
        let starts = [now.clone(), now.add(&quarter_hour())?];
        let reading = |second: i64| {
            sample(
                second,
                if py::modulo_int(second, 86400)? < 36000 {
                    1.
                } else {
                    0.
                },
            )
        };
        let seconds = -12 * 86400..=0;
        let sparse = seconds
            .clone()
            .step_by(900)
            .map(reading)
            .collect::<Result<Vec<_>>>()?;
        let options = ForecastOptions::default();
        let expected =
            forecast_presence(&sparse, "motion", &now, &starts, "UTC", &settings, &options)?;
        let mut quarters = Quarters::default();
        let detected = |s: &MeasurementSample| Ok(s.value == Some(1.));
        for second in seconds {
            let sample = reading(second)?;
            quarters.push(
                sample.date_time.timestamp()?,
                &sample,
                0.,
                &settings,
                &detected,
            )?;
        }
        quarters.close(None, 0., &settings, &detected)?;
        let (actual, diagnostics) = forecast_from_history(
            History::Observed(&quarters),
            "motion",
            &now,
            &starts,
            "UTC",
            &settings,
            &options,
        )?;
        assert!(diagnostics.has_valid && diagnostics.fresh && !diagnostics.insufficient);
        assert_eq!(actual.len(), expected.len());
        for (row, reference) in actual.iter().zip(&expected) {
            let dump = |v| model_dump_json(v, &DumpOptions::default(), None).unwrap();
            assert_eq!(dump(row), dump(reference));
        }
        Ok(())
    }

    #[test]
    fn latest_replacement_and_invalid_gaps_control_sensor_state() -> Result<()> {
        let mut settings = PresenceForecastSettings::from_value(&Value::Dict(Dict::new()))?;
        settings.absence_delay_seconds = 90;
        settings.sample_max_age_seconds = 90;
        settings.occupancy_hold_seconds = 300;
        let now = sample(0, 0.)?.date_time;
        let mut history = Quarters::default();
        let seen = |s: &MeasurementSample| Ok(s.value == Some(1.));
        let mut invalid = sample(-90, 1.)?;
        invalid.quality.status = SampleStatus::Invalid;
        for row in [sample(-300, 1.)?, sample(-90, 1.)?, invalid, sample(0, 0.)?] {
            history.push(row.date_time.timestamp()?, &row, 0., &settings, &seen)?;
        }
        history.close(None, 0., &settings, &seen)?;
        assert_eq!(
            history.sensor(&now, 0., &settings)?,
            (Sensor::Present, true)
        );
        settings.occupancy_hold_seconds = 299;
        assert_eq!(
            history.sensor(&now, 0., &settings)?,
            (Sensor::Unknown, true)
        );
        assert_eq!(history.occurrences[&-900], (90., 90.));
        assert!(
            history
                .push(-1., &sample(-1, 0.)?, 0., &settings, &seen)
                .is_err()
        );
        Ok(())
    }
}
