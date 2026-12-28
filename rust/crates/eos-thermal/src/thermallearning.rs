//! `thermal/thermallearning.py`: causal room-state estimation and the bounded RC2 fit from
//! measurement samples.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use eos_numeric::{NdArray, math, np, py, pyfmt};
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::Value;
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::from_datetime;
use eos_scipy::linalg::expm;
use eos_scipy::openblas::matrix_dot_vector;
use eos_scipy::optimize::{LeastSquaresError, Loss, Options, PerParameter, least_squares};
use eos_time::datetime::DateTime;

use crate::error::{Error, Result};
use crate::fields::{build, thermal_config};
use crate::number::Number;
use crate::quality::MeasurementSample;
use crate::thermalmodels::{
    RoomModel, RoomModelKind, finite_number, thermal_building_rc2_parameters, thermal_model,
    thermal_rc2_parameters, thermal_state,
};

/// `DEFAULT_MIN_MODEL_INPUT_W`: the lowest plausible signed model input where the caller
/// knows no device size.
pub const DEFAULT_MIN_MODEL_INPUT_W: f64 = -30000.0;

/// Python's `x < n`, `x > n` of a float and an int: an exact comparison, `None` for NaN.
pub(crate) fn compare_float_int(x: f64, n: i128) -> Option<Ordering> {
    if x.is_nan() {
        return None;
    }
    if x.is_infinite() || x.abs() >= 1e30 {
        return Some(if x > 0.0 {
            Ordering::Greater
        } else {
            Ordering::Less
        });
    }
    let whole = x.trunc();
    #[allow(clippy::cast_possible_truncation)]
    let integer = whole as i128;
    Some(match integer.cmp(&n) {
        Ordering::Equal => x.partial_cmp(&whole).unwrap_or(Ordering::Equal),
        order => order,
    })
}

/// `bisect.bisect_right(a, x)`.
pub(crate) fn bisect_right(a: &[f64], x: f64) -> usize {
    let (mut lo, mut hi) = (0, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x < a[mid] {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// `now.tzinfo is None or now.utcoffset() is None`.
pub(crate) fn is_naive(dt: &DateTime) -> Result<bool> {
    Ok(dt.tz.is_none() || dt.utcoffset()?.is_none())
}

/// `measured_samples`: the samples at or before `now`, the last one of each timestamp, in
/// the order of their timestamps.
///
/// # Errors
///
/// `ValueError` for a naive `now`.
pub fn measured_samples(
    samples: &[MeasurementSample],
    now: &DateTime,
) -> Result<Vec<MeasurementSample>> {
    if is_naive(now)? {
        return Err(Error::value("Timezone-aware sampling boundary required"));
    }
    // A dict by timestamp: a later sample replaces the value of an equal key.
    let mut latest: Vec<(f64, &MeasurementSample)> = Vec::new();
    let mut index: HashMap<u64, usize> = HashMap::new();
    for sample in samples {
        let stamp = sample.timestamp()?;
        if stamp <= now.timestamp()? {
            // `0.0` and `-0.0` are one key.
            let bits = (stamp + 0.0).to_bits();
            match index.get(&bits) {
                Some(&position) => latest[position].1 = sample,
                None => {
                    index.insert(bits, latest.len());
                    latest.push((stamp, sample));
                }
            }
        }
    }
    latest.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    Ok(latest
        .into_iter()
        .map(|(_, sample)| sample.clone())
        .collect())
}

/// `latest_measurement`: the newest sample, which must be a fresh measured value.
///
/// # Errors
///
/// `ValueError` without samples, for a newest sample that is not a fresh real value, and
/// for a naive `now`.
pub fn latest_measurement(
    samples: &[MeasurementSample],
    now: &DateTime,
    maximum_age_seconds: i64,
) -> Result<MeasurementSample> {
    let mut rows = measured_samples(samples, now)?;
    let Some(sample) = rows.pop() else {
        return Err(Error::value("No measured source samples"));
    };
    let stale = || -> Result<bool> {
        let age = now.timestamp()? - sample.timestamp()?;
        Ok(compare_float_int(age, i128::from(maximum_age_seconds)) == Some(Ordering::Greater))
    };
    if sample.measured_value().is_none() || stale()? {
        return Err(Error::value(format!(
            "Missing, invalid or stale measurement: {}",
            sample.key
        )));
    }
    Ok(sample)
}

/// `_sample_at_indexed`: the held measured value at `at`, `None` where it is missing,
/// invalid or older than the lease.
fn sample_at_indexed(
    samples: &[MeasurementSample],
    stamps: &[f64],
    at: f64,
    max_age_seconds: i64,
) -> Result<Option<f64>> {
    if max_age_seconds <= 0 {
        return Err(Error::value("Sample hold lease must be positive"));
    }
    let Some(i) = bisect_right(stamps, at).checked_sub(1) else {
        return Ok(None);
    };
    let row = &samples[i];
    let Some(value) = row.measured_value() else {
        return Ok(None);
    };
    if compare_float_int(at - stamps[i], i128::from(max_age_seconds)) == Some(Ordering::Greater) {
        return Ok(None);
    }
    Ok(Some(value))
}

/// The timestamps of samples.
fn stamps_of(rows: &[MeasurementSample]) -> Result<Vec<f64>> {
    rows.iter().map(MeasurementSample::timestamp).collect()
}

/// `sample_values`: the held measured value at each time, with one causal sorted index.
///
/// # Errors
///
/// `ValueError` for a lease that is not positive and for naive times.
pub fn sample_values(
    samples: &[MeasurementSample],
    times: &[DateTime],
    max_age_seconds: i64,
) -> Result<Vec<Option<f64>>> {
    if times.is_empty() {
        return Ok(Vec::new());
    }
    // `max(times, key=timestamp)`: the first of the largest.
    let mut latest = &times[0];
    let mut latest_stamp = latest.timestamp()?;
    for time in &times[1..] {
        let stamp = time.timestamp()?;
        if stamp > latest_stamp {
            latest = time;
            latest_stamp = stamp;
        }
    }
    let rows = measured_samples(samples, latest)?;
    let stamps = stamps_of(&rows)?;
    times
        .iter()
        .map(|at| sample_at_indexed(&rows, &stamps, at.timestamp()?, max_age_seconds))
        .collect()
}

/// `rc2_transition`: the exact room/mass transition of `seconds`, a 4 x 4 matrix in C
/// order with the input in watts (column 2) and the outdoor temperature (column 3).
///
/// # Errors
///
/// `ValueError` for a duration that is not finite and nonnegative, `ZeroDivisionError` for
/// a mass capacity ratio of zero.
pub fn rc2_transition(model: &RoomModel, seconds: f64) -> Result<NdArray<f64>> {
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(Error::value(
            "Transition duration must be finite and nonnegative",
        ));
    }
    let gain = model.gain_kelvin_per_kwh;
    let (loss, exchange, ratio) = (
        model.room_loss_per_hour,
        model.room_mass_exchange_per_hour,
        model.mass_capacity_ratio,
    );
    let mut a = [0.0; 16];
    a[0] = -loss - exchange;
    a[1] = exchange;
    a[4] = py::true_div(exchange, ratio)?;
    a[5] = py::true_div(-exchange, ratio)?;
    a[2] = gain / 1000.0;
    a[3] = loss;
    let scaled: Vec<f64> = a.iter().map(|value| value * seconds / 3600.0).collect();
    let matrix = NdArray::from_vec(&[4, 4], scaled).map_err(|e| Error::value(format!("{e:?}")))?;
    expm(&matrix).map_err(|e| Error::from_exception(&e))
}

/// One step `transition[:2, :2] @ state + transition[:2, 2] * input + transition[:2, 3] *
/// outside` of the projection and of the fit.
fn rc2_step(transition: &[f64], state: [f64; 2], input: f64, outside: f64) -> [f64; 2] {
    let block = [transition[0], transition[1], transition[4], transition[5]];
    let product = matrix_dot_vector(&block, 2, 2, &state);
    [
        product[0] + transition[2] * input + transition[3] * outside,
        product[1] + transition[6] * input + transition[7] * outside,
    ]
}

/// A value of the diagnostics of [`estimate_thermal_state`]: `bool | float | str`.
#[derive(Debug, Clone, PartialEq)]
pub enum Diagnostic {
    /// A `bool`.
    Bool(bool),
    /// A `float`.
    Float(f64),
    /// A `str`.
    Str(String),
}

/// The keyword arguments of [`estimate_thermal_state`] that have defaults.
#[derive(Debug, Clone)]
pub struct StateOptions<'a> {
    /// `power_to_model_input`, default `1.0`.
    pub power_to_model_input: f64,
    /// `negative_idle_tolerance_w`, default `0.0`. An int, as Python compares it exactly.
    pub negative_idle_tolerance_w: Number,
    /// `model_input_power_w`, default `None`. An int, as Python compares it exactly.
    pub model_input_power_w: Option<Number>,
    /// `model_input_history`, default `None`.
    pub model_input_history: Option<&'a [MeasurementSample]>,
    /// `room_observation_window_seconds`, default `None`: `float(seconds)`, the first
    /// thing the reference does with it.
    pub room_observation_window_seconds: Option<f64>,
    /// `min_model_input_w`, default [`DEFAULT_MIN_MODEL_INPUT_W`]. An int, as Python
    /// compares it exactly.
    pub min_model_input_w: Number,
}

impl Default for StateOptions<'_> {
    fn default() -> Self {
        Self {
            power_to_model_input: 1.0,
            negative_idle_tolerance_w: Number::Float(0.0),
            model_input_power_w: None,
            model_input_history: None,
            room_observation_window_seconds: None,
            min_model_input_w: Number::Float(DEFAULT_MIN_MODEL_INPUT_W),
        }
    }
}

/// The diagnostics dict of [`estimate_thermal_state`], in the order of the reference.
pub type Diagnostics = Vec<(&'static str, Diagnostic)>;

/// Sets an entry of a dict in Python's way: a key keeps its first position.
fn set(dict: &mut Diagnostics, key: &'static str, value: Diagnostic) {
    match dict.iter_mut().find(|(name, _)| *name == key) {
        Some(entry) => entry.1 = value,
        None => dict.push((key, value)),
    }
}

/// `estimate_thermal_state`: filters the latent mass from past room data, then projects
/// fresh inputs to the plan start. Returns the validated `ThermalState` and the
/// diagnostics.
///
/// # Errors
///
/// The `ValueError`s of the reference for invalid arguments, missing, stale or implausible
/// inputs and insufficient history; the `ValidationError` of the state.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn estimate_thermal_state(
    model: &RoomModel,
    room: &[MeasurementSample],
    outdoor: &[MeasurementSample],
    power: &[MeasurementSample],
    now: &DateTime,
    start: &DateTime,
    max_age_seconds: i64,
    minimum_history_hours: i64,
    options: &StateOptions<'_>,
) -> Result<(Value, Diagnostics)> {
    let lead = start.timestamp()? - now.timestamp()?;
    if !(0.0..=900.0).contains(&lead) {
        return Err(Error::value(
            "State projection requires a prospective start within fifteen minutes",
        ));
    }
    let gain = options.power_to_model_input;
    let tolerance = &options.negative_idle_tolerance_w;
    // The `or` chain of the reference: `math.isfinite` of an int beyond the float range
    // raises `OverflowError` where it is evaluated.
    if !gain.is_finite()
        || gain <= 0.0
        || !tolerance.to_f64()?.is_finite()
        || tolerance.compare_f64(0.0) == Some(Ordering::Less)
    {
        return Err(Error::value(
            "Positive finite input gain and nonnegative idle tolerance required",
        ));
    }
    // `x < -tolerance` compares a float with the negated int exactly.
    let negative_tolerance = tolerance.neg();
    let below_tolerance =
        |watts: f64| negative_tolerance.compare_f64(watts) == Some(Ordering::Greater);
    let minimum = &options.min_model_input_w;
    if !minimum.to_f64()?.is_finite() || minimum.compare_f64(0.0) == Some(Ordering::Greater) {
        return Err(Error::value(
            "The lowest plausible model input must be finite and not positive",
        ));
    }
    // `format(int, ".0f")` formats `float(int)`.
    let minimum_text = pyfmt::float_fixed(minimum.to_f64()?, 0);
    let override_w = match &options.model_input_power_w {
        Some(value) => {
            if !value.to_f64()?.is_finite() {
                return Err(Error::value("Model input override must be finite"));
            }
            if value.compare(minimum) == Some(Ordering::Less) {
                return Err(Error::value(format!(
                    "Model input override {} W is below the plausible minimum {minimum_text} W \
                     (sensor error)",
                    pyfmt::float_fixed(value.to_f64()?, 0),
                )));
            }
            // NumPy converts the int where the projection multiplies it.
            Some(value.to_f64()?)
        }
        None => None,
    };
    let room = measured_samples(room, now)?;
    let source = latest_measurement(&room, now, max_age_seconds)?;
    let outside = latest_measurement(outdoor, now, max_age_seconds)?;
    let electric = latest_measurement(power, now, max_age_seconds)?;
    let source_stamp = source.timestamp()?;
    let now_stamp = now.timestamp()?;
    let start_stamp = start.timestamp()?;
    // `latest_measurement` returned finite measured values.
    let (Some(source_value), Some(_), Some(electric_value)) =
        (source.value, outside.value, electric.value)
    else {
        return Err(Error::value("Missing state inputs"));
    };
    if below_tolerance(electric_value) {
        return Err(Error::value(
            "Negative source power exceeds the declared idle-noise tolerance",
        ));
    }
    let first = room.iter().find(|row| {
        row.quality.status == crate::quality::SampleStatus::Measured && row.value.is_some()
    });
    let Some((first, Some(first_value))) = first.map(|row| (row, row.value)) else {
        return Err(Error::value(
            "Insufficient room history for latent mass initialization",
        ));
    };
    let mut mass = first_value;
    let first_stamp = first.timestamp()?;
    let mut segment_start = first_stamp;
    let mut restarted_after_gap = false;
    let rate = py::true_div(
        -model.room_mass_exchange_per_hour,
        model.mass_capacity_ratio,
    )?;
    let step = math::exp(rate / 60.0).map_err(|e| Error::from_exception(&e))?;
    let (mut covered, mut count): (i64, i64) = (0, 0);
    let mut last_good = first_stamp;
    let mut long_gap_open = false;
    let ceiling = py::ceil(first_stamp / 60.0).map_err(|e| Error::from_exception(&e))?;
    #[allow(clippy::cast_precision_loss)]
    let mut cursor = (ceiling * 60) as f64;
    let room_stamps = stamps_of(&room)?;
    let mut smoothing: Diagnostics = Vec::new();
    let mut smoothed_room: Option<f64> = None;
    let mut center = source_stamp;
    if let Some(window) = options.room_observation_window_seconds {
        if !window.is_finite() || window <= 0.0 {
            return Err(Error::value("Room observation window must be positive"));
        }
        smoothing = vec![
            ("room_state_window_seconds", Diagnostic::Float(window)),
            ("room_state_raw_c", Diagnostic::Float(source_value)),
            ("room_state_window_values", Diagnostic::Float(0.0)),
            ("room_state_smoothing_used", Diagnostic::Bool(false)),
        ];
        let t_end = source_stamp;
        let mut in_window = 0_usize;
        for (row, stamp) in room.iter().zip(&room_stamps) {
            if t_end - window < *stamp && *stamp <= t_end && row.measured_value().is_some() {
                in_window += 1;
            }
        }
        #[allow(clippy::cast_precision_loss)]
        set(
            &mut smoothing,
            "room_state_window_values",
            Diagnostic::Float(in_window as f64),
        );
        if in_window < 3 {
            set(
                &mut smoothing,
                "room_state_smoothing_fallback",
                Diagnostic::Str("fewer than three measured values in window".into()),
            );
        } else {
            let steps = py::floor_div(window, 60.0)?;
            let steps = py::int(steps).unwrap_or(0).max(0);
            let mut held_values = Vec::new();
            let mut grid_len: i64 = 0;
            for i in 0..steps {
                #[allow(clippy::cast_precision_loss)]
                let at = t_end - window + 60.0 * (i + 1) as f64;
                grid_len += 1;
                if let Some(value) = sample_at_indexed(&room, &room_stamps, at, max_age_seconds)? {
                    held_values.push(value);
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let needed = py::max(3, py::int(0.8 * grid_len as f64).unwrap_or(0));
            #[allow(clippy::cast_possible_wrap)]
            if held_values.len() as i64 >= needed {
                #[allow(clippy::cast_precision_loss)]
                let mean = py::sum(&held_values) / held_values.len() as f64;
                smoothed_room = Some(mean);
                center = t_end - window / 2.0;
                set(
                    &mut smoothing,
                    "room_state_smoothing_used",
                    Diagnostic::Bool(true),
                );
            } else {
                set(
                    &mut smoothing,
                    "room_state_smoothing_fallback",
                    Diagnostic::Str("window coverage below eighty percent".into()),
                );
            }
        }
    }
    let mut mass_at_center: Option<f64> = None;
    while cursor < source_stamp {
        if smoothed_room.is_some() && mass_at_center.is_none() && cursor >= center {
            mass_at_center = Some(mass);
        }
        if let Some(value) = sample_at_indexed(&room, &room_stamps, cursor, max_age_seconds)? {
            if long_gap_open {
                // Never propagate a latent mass estimate across a long outage.
                mass = value;
                segment_start = cursor;
                covered = 0;
                count = 0;
                restarted_after_gap = true;
                long_gap_open = false;
            } else {
                mass = step * mass + (1.0 - step) * value;
            }
            count += 1;
            covered += 1;
            last_good = cursor;
        } else if cursor - last_good > 1800.0 {
            long_gap_open = true;
        } else {
            count += 1;
        }
        cursor += 60.0;
    }
    let history = compare_float_int(
        source_stamp - segment_start,
        i128::from(minimum_history_hours) * 3600,
    );
    if long_gap_open || history == Some(Ordering::Less) {
        return Err(Error::value(
            "Insufficient contiguous room history after last long gap",
        ));
    }
    if count == 0 || py::true_div_int(covered, count)? < 0.9 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "`f\"{max_age_seconds:g}\"` converts the int to a float"
        )]
        let lease = pyfmt::float_general(max_age_seconds as f64);
        return Err(Error::value(format!(
            "Room-history coverage below ninety percent: each reading counts for {lease} s \
             (thermal.measurement_max_age_seconds), which has to be more than the time between \
             two readings"
        )));
    }
    if smoothed_room.is_some() {
        // The earlier start needs measured power and outdoor values from there on.
        let probe_power = measured_samples(power, now)?;
        let probe_outdoor = measured_samples(outdoor, now)?;
        let probe_power_t = stamps_of(&probe_power)?;
        let probe_outdoor_t = stamps_of(&probe_outdoor)?;
        let mut probe = center;
        while probe < source_stamp {
            let at = py::min(probe, now_stamp);
            let missing = sample_at_indexed(&probe_power, &probe_power_t, at, max_age_seconds)?
                .is_none()
                || sample_at_indexed(&probe_outdoor, &probe_outdoor_t, at, max_age_seconds)?
                    .is_none();
            if missing {
                smoothed_room = None;
                center = source_stamp;
                set(
                    &mut smoothing,
                    "room_state_smoothing_used",
                    Diagnostic::Bool(false),
                );
                set(
                    &mut smoothing,
                    "room_state_smoothing_fallback",
                    Diagnostic::Str("projection inputs missing in window".into()),
                );
                break;
            }
            probe += 60.0;
        }
    }
    let mut state = if let Some(smoothed) = smoothed_room {
        set(
            &mut smoothing,
            "room_state_smoothed_c",
            Diagnostic::Float(smoothed),
        );
        set(
            &mut smoothing,
            "room_state_projection_start_offset_seconds",
            Diagnostic::Float(source_stamp - center),
        );
        [smoothed, mass_at_center.unwrap_or(mass)]
    } else {
        [source_value, mass]
    };
    // Observed inputs up to `now`; only the unobserved lead may assume a held input.
    let power_rows = measured_samples(power, now)?;
    let outdoor_rows = measured_samples(outdoor, now)?;
    let power_stamps = stamps_of(&power_rows)?;
    let outdoor_stamps = stamps_of(&outdoor_rows)?;
    let heat_rows = match options.model_input_history {
        Some(history) => Some(measured_samples(history, now)?),
        None => None,
    };
    let heat_stamps = match &heat_rows {
        Some(rows) => stamps_of(rows)?,
        None => Vec::new(),
    };
    let mut cursor = center;
    let mut measured_projection_seconds = 0.0;
    while cursor < start_stamp {
        let next_cursor = py::min(cursor + 60.0, start_stamp);
        let at = py::min(cursor, now_stamp);
        let watts = sample_at_indexed(&power_rows, &power_stamps, at, max_age_seconds)?;
        let outside_c = sample_at_indexed(&outdoor_rows, &outdoor_stamps, at, max_age_seconds)?;
        let (Some(watts), Some(outside_c)) = (watts, outside_c) else {
            return Err(Error::value("Projection input history is stale"));
        };
        if below_tolerance(watts) {
            return Err(Error::value(
                "Negative source power exceeds the declared idle-noise tolerance",
            ));
        }
        let transition = rc2_transition(model, next_cursor - cursor)?;
        let mut model_watts = match override_w {
            None => py::max(0.0, watts) * gain,
            Some(value) => value,
        };
        if let Some(rows) = &heat_rows {
            let heat = sample_at_indexed(rows, &heat_stamps, at, max_age_seconds)?;
            let Some(heat) = heat.filter(|heat| heat.is_finite()) else {
                return Err(Error::value(
                    "Projection thermal input history is stale or not finite",
                ));
            };
            if minimum.compare_f64(heat) == Some(Ordering::Greater) {
                return Err(Error::value(format!(
                    "Projection thermal input history has {} W, below the plausible minimum \
                     {minimum_text} W (sensor error)",
                    pyfmt::float_fixed(heat, 0),
                )));
            }
            // A negative delivered heat is real: the model input is signed.
            model_watts = heat;
        }
        state = rc2_step(transition.as_slice(), state, model_watts, outside_c);
        if override_w.is_none() || heat_rows.is_some() {
            measured_projection_seconds += py::max(0.0, py::min(next_cursor, now_stamp) - cursor);
        }
        cursor = next_cursor;
    }
    let state_value = build(
        thermal_state(),
        vec![
            ("estimated_at", from_datetime(start.clone())),
            (
                "based_on_observed_at",
                from_datetime(source.date_time.clone()),
            ),
            ("room_temperature_c", Value::Float(state[0])),
            ("mass_temperature_c", Value::Float(state[1])),
        ],
    )?;
    let coverage = py::true_div_int(covered, count)?;
    let mut diagnostics: Diagnostics = vec![
        ("mass_is_measured", Diagnostic::Bool(false)),
        ("room_history_coverage", Diagnostic::Float(coverage)),
        (
            "mass_initialization",
            Diagnostic::Str("First contiguous room temperature; causal room filter".into()),
        ),
        (
            "mass_history_restarted_after_gap",
            Diagnostic::Bool(restarted_after_gap),
        ),
        (
            "mass_history_hours",
            Diagnostic::Float((source_stamp - segment_start) / 3600.0),
        ),
        (
            "projection_seconds",
            Diagnostic::Float(start_stamp - source_stamp),
        ),
        (
            "projection_input_hold_assumed",
            Diagnostic::Bool(start_stamp > now_stamp),
        ),
        (
            "projection_measured_input_seconds",
            Diagnostic::Float(measured_projection_seconds),
        ),
        (
            "projection_thermal_input_estimate_held",
            Diagnostic::Bool(override_w.is_some() && heat_rows.is_none()),
        ),
        (
            "projection_thermal_history_used",
            Diagnostic::Bool(heat_rows.is_some()),
        ),
        (
            "projection_unobserved_seconds",
            Diagnostic::Float(py::max(0.0, start_stamp - now_stamp)),
        ),
        (
            "negative_power_floored_to_zero",
            Diagnostic::Bool(electric_value < 0.0),
        ),
        (
            "model_input_power_override_used",
            Diagnostic::Bool(override_w.is_some()),
        ),
        (
            "room_observation_age_seconds",
            Diagnostic::Float(now_stamp - source_stamp),
        ),
        (
            "power_observation_age_seconds",
            Diagnostic::Float(now_stamp - electric.timestamp()?),
        ),
        (
            "outdoor_observation_age_seconds",
            Diagnostic::Float(now_stamp - outside.timestamp()?),
        ),
    ];
    for (key, value) in smoothing {
        set(&mut diagnostics, key, value);
    }
    Ok((state_value, diagnostics))
}

/// `ThermalFitResult`: the conditional parameter estimate and its held-out error.
pub fn thermal_fit_result() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalFitResult")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field(
                "model",
                Type::Union(vec![
                    Type::Model(Arc::clone(thermal_building_rc2_parameters())),
                    Type::Model(Arc::clone(thermal_rc2_parameters())),
                ]),
                Field::required(),
            )
            .field("training_intervals", Type::Int, Field::required())
            .field("validation_origins", Type::Int, Field::required())
            .field(
                "heldout_known_input_mae_c",
                finite_number(),
                Field::required().ge(0),
            )
            .field("fitted_until", pt::datetime(), Field::required())
            .field(
                "input_basis",
                Type::Literal(vec![Value::from("electric"), Value::from("thermal")]),
                Field::required(),
            )
            .field("physical_savings_proven", Type::Bool, Field::default(false))
            .build()
    })
}

/// `np.nanstd(a)` of float64 values, numpy 2.4.6 (`_nanvar` with `ddof=0`, then `sqrt`).
pub(crate) fn nanstd(values: &[f64]) -> f64 {
    let mask: Vec<bool> = values.iter().map(|value| value.is_nan()).collect();
    let arr: Vec<f64> = values
        .iter()
        .zip(&mask)
        .map(|(value, nan)| if *nan { 0.0 } else { *value })
        .collect();
    let count = mask.iter().filter(|nan| !**nan).count();
    #[allow(clippy::cast_precision_loss)]
    let cnt = count as f64;
    let avg = np::sum(&arr) / cnt;
    let squares: Vec<f64> = arr
        .iter()
        .zip(&mask)
        .map(|(value, nan)| {
            let deviation = if *nan { 0.0 } else { value - avg };
            deviation * deviation
        })
        .collect();
    let mut var = np::sum(&squares) / cnt;
    if count == 0 {
        var = f64::NAN;
    }
    var.sqrt()
}

/// `model_from(theta)` of `fit_room_model`: the rates `np.exp(theta)` as a model of the
/// input basis, validated.
fn model_from(theta: &[f64], basis: RoomModelKind) -> Result<(RoomModel, Value)> {
    let rates: Vec<f64> = theta.iter().map(|value| value.exp()).collect();
    let model = RoomModel {
        kind: basis,
        room_loss_per_hour: rates[0],
        room_mass_exchange_per_hour: rates[1],
        mass_capacity_ratio: rates[2],
        gain_kelvin_per_kwh: rates[3],
    };
    let instance = model.to_instance()?;
    Ok((model, instance))
}

/// `errors(theta, selected)` of `fit_room_model`: the room errors after six steps from each
/// origin.
fn fit_errors(
    theta: &[f64],
    selected: &[usize],
    basis: RoomModelKind,
    room: &[f64],
    power: &[f64],
    outside: &[f64],
) -> Result<Vec<f64>> {
    let (model, _) = model_from(theta, basis)?;
    rollout_errors(&model, selected, room, power, outside)
}

fn rollout_errors(
    model: &RoomModel,
    selected: &[usize],
    room: &[f64],
    power: &[f64],
    outside: &[f64],
) -> Result<Vec<f64>> {
    let transition = rc2_transition(model, 300.0)?;
    let transition = transition.as_slice();
    let n = room.len();
    let mut mass = vec![0.0; n];
    let Some(first) = room.iter().find(|value| value.is_finite()) else {
        return Err(Error::Other {
            class: "IndexError",
            message: "index 0 is out of bounds for axis 0 with size 0".into(),
        });
    };
    mass[0] = *first;
    let rate = py::true_div(
        -model.room_mass_exchange_per_hour,
        model.mass_capacity_ratio,
    )?;
    let decay = math::exp(rate / 12.0).map_err(|e| Error::from_exception(&e))?;
    for i in 1..n {
        let held = if room[i - 1].is_finite() {
            room[i - 1]
        } else {
            mass[i - 1]
        };
        mass[i] = decay * mass[i - 1] + (1.0 - decay) * held;
    }
    let mut output = Vec::with_capacity(selected.len());
    for &origin in selected {
        let mut state = [room[origin], mass[origin]];
        for k in origin..origin + 6 {
            state = rc2_step(transition, state, power[k], outside[k]);
        }
        output.push(state[0] - room[origin + 6]);
    }
    Ok(output)
}

/// Reference rejection message for a room model above the holdout limit.
pub const ADMISSION_ERROR: &str =
    "Known-input held-out room model does not meet the 0.75 K admission bound";

/// Observational scores for the same half-hour windows, with known measured inputs.
pub struct Comparison {
    /// Delivered-heat rates only when the fit passed admission. Never installed here.
    pub model: Option<RoomModel>,
    /// Number of training windows.
    pub training: usize,
    /// Number of chronological holdout windows.
    pub validation: usize,
    /// Candidate mean absolute error in kelvin.
    pub candidate: f64,
    /// Hold-current-temperature error in kelvin.
    pub persistence: f64,
    /// Configured delivered-heat model error, if comparable.
    pub configured: Option<f64>,
    /// A rate approached a calibration limit.
    pub at_bound: bool,
}

/// Evaluate a candidate without mutating planning settings.
///
/// # Errors
/// As for [fit_room_model]. Inputs must be measured and have a delivered heat basis.
pub fn compare_room_model(
    times: &[DateTime],
    room: &[Option<f64>],
    outdoor: &[Option<f64>],
    heat: &[Option<f64>],
    configured: Option<&RoomModel>,
) -> Result<Comparison> {
    let mut scores = None;
    fitted(
        times,
        room,
        outdoor,
        heat,
        "thermal",
        Some((configured, &mut scores)),
    )?;
    scores.ok_or_else(|| Error::value("Missing fit comparison"))
}

/// `fit_room_model`: fits bounded positive RC2 rates on 30-minute windows of a five-minute
/// grid and checks them on the held-out final third. Returns the validated
/// `ThermalFitResult`.
///
/// # Errors
///
/// The `ValueError`s of the reference for invalid inputs, too little data and a fit that
/// misses the admission bound; the errors of `least_squares`; the `ValidationError` of a
/// model.
#[allow(clippy::too_many_lines)]
pub fn fit_room_model(
    times: &[DateTime],
    room_c: &[Option<f64>],
    outdoor_c: &[Option<f64>],
    input_w: &[Option<f64>],
    input_basis: &str,
) -> Result<Value> {
    fitted(times, room_c, outdoor_c, input_w, input_basis, None)
}

#[allow(clippy::too_many_lines)]
fn fitted(
    times: &[DateTime],
    room_c: &[Option<f64>],
    outdoor_c: &[Option<f64>],
    input_w: &[Option<f64>],
    input_basis: &str,
    comparison: Option<(Option<&RoomModel>, &mut Option<Comparison>)>,
) -> Result<Value> {
    let n = times.len();
    let basis = match input_basis {
        "electric" => RoomModelKind::Electric,
        "thermal" => RoomModelKind::Building,
        _ => return Err(Error::value("Unknown room model input basis")),
    };
    for time in times {
        if is_naive(time)? {
            return Err(Error::value("Timezone-aware fitting times required"));
        }
    }
    if n < 288
        || !(room_c.len() == outdoor_c.len()
            && outdoor_c.len() == input_w.len()
            && input_w.len() == n)
    {
        return Err(Error::value(
            "Room fitting requires at least 24 hours of aligned five-minute data",
        ));
    }
    for pair in times.windows(2) {
        if pair[1].timestamp()? - pair[0].timestamp()? != 300.0 {
            return Err(Error::value(
                "Room fitting requires a preserved five-minute time grid",
            ));
        }
    }
    let array = |values: &[Option<f64>]| -> Vec<f64> {
        values
            .iter()
            .map(|value| value.unwrap_or(f64::NAN))
            .collect()
    };
    let room = array(room_c);
    let outside = array(outdoor_c);
    let power = array(input_w);
    let valid: Vec<bool> = (0..n)
        .map(|i| {
            room[i].is_finite() && outside[i].is_finite() && power[i].is_finite() && power[i] >= 0.0
        })
        .collect();
    let split = n * 2 / 3;
    let origins: Vec<usize> = (0..n - 6)
        .step_by(6)
        .filter(|&i| valid[i..i + 7].iter().all(|v| *v))
        .collect();
    let train: Vec<usize> = origins.iter().copied().filter(|i| i + 6 < split).collect();
    let test: Vec<usize> = origins.iter().copied().filter(|i| *i >= split).collect();
    if train.len() < 20 || test.len() < 8 || nanstd(&power[..split]) < 50.0 {
        return Err(Error::value(
            "Insufficient covered heating variation or held-out calibration windows",
        ));
    }
    let lower: Vec<f64> = [0.002_f64, 0.005, 0.2, 0.02]
        .iter()
        .map(|v| v.ln())
        .collect();
    let upper: Vec<f64> = [1.0_f64, 5.0, 40.0, 30.0].iter().map(|v| v.ln()).collect();
    let x0: Vec<f64> = [0.1_f64, 0.3, 4.0, 1.0].iter().map(|v| v.ln()).collect();
    let options = Options {
        lower: PerParameter::Each(lower.clone()),
        upper: PerParameter::Each(upper.clone()),
        loss: Loss::SoftL1,
        f_scale: 0.2,
        max_nfev: Some(120),
        ..Options::default()
    };
    let fit = least_squares(
        |theta: &[f64]| fit_errors(theta, &train, basis, &room, &power, &outside),
        &x0,
        &options,
    )
    .map_err(|error| match error {
        LeastSquaresError::Residual(error) => error,
        other => Error::from_exception(&other),
    })?;
    let heldout = fit_errors(&fit.x, &test, basis, &room, &power, &outside)?;
    let absolute: Vec<f64> = heldout.iter().map(|value| value.abs()).collect();
    let score = np::mean(&absolute);
    let admitted = fit.success && score.is_finite() && score <= 0.75;
    // Keep finite held-out errors visible to observers even on rejection.
    if !admitted && (comparison.is_none() || !score.is_finite()) {
        return Err(Error::value(ADMISSION_ERROR));
    }
    let (candidate, model) = model_from(&fit.x, basis)?;
    if let Some((configured, scores)) = comparison {
        let persistence = np::mean(
            &test
                .iter()
                .map(|&i| (room[i] - room[i + 6]).abs())
                .collect::<Vec<_>>(),
        );
        let baseline = configured
            .filter(|m| m.kind == RoomModelKind::Building)
            .map(|m| rollout_errors(m, &test, &room, &power, &outside))
            .transpose()?
            .map(|errors| np::mean(&errors.iter().map(|e| e.abs()).collect::<Vec<_>>()))
            .filter(|x| x.is_finite());
        *scores = Some(Comparison {
            model: admitted.then_some(candidate),
            training: train.len(),
            validation: test.len(),
            candidate: score,
            persistence,
            configured: baseline,
            at_bound: fit
                .x
                .iter()
                .zip(lower.iter().zip(upper.iter()))
                .any(|(x, (lo, hi))| x - lo < 1e-4 || hi - x < 1e-4),
        });
    }
    if !admitted {
        // Only the observational caller reaches this branch. No model is returned.
        return Ok(Value::None);
    }
    let count = |items: usize| Value::from(i64::try_from(items).unwrap_or(i64::MAX));
    build(
        thermal_fit_result(),
        vec![
            ("model", model),
            ("training_intervals", count(train.len() * 6)),
            ("validation_origins", count(test.len())),
            ("heldout_known_input_mae_c", Value::Float(score)),
            ("fitted_until", from_datetime(times[split].clone())),
            ("input_basis", Value::from(input_basis)),
        ],
    )
}

/// `annual_heat_loss_prior`: W/K from a declared space heat and a complete weather year.
///
/// The amount, the readings and the heating limit are ints or floats, as Python accepts
/// them, and stay ints as long as Python keeps them ints: the difference of an int limit
/// and an int reading, its product with the interval and the amount times 1000 are exact,
/// and the true divisions by 3600 and by the degree-hours round once.
///
/// # Errors
///
/// `ValueError` for an amount that is not positive and finite, an interval that is not
/// positive, a weather series that is not one year of finite values, and a year without
/// heating degree-hours; `OverflowError` for an int amount, limit or reading beyond the
/// float range (`math.isfinite`), an int degree-hour term beyond it ("integer division
/// result too large for a float") and an int amount whose product with 1000 is.
pub fn annual_heat_loss_prior(
    delivered_space_heat_kwh: &Number,
    outdoor_temperatures_c: &[Number],
    heating_limit_c: &Number,
    interval_seconds: i64,
) -> Result<f64> {
    let refused =
        || Error::value("A positive space-heat amount and one complete weather year are required");
    // The `or` chain of the reference: each `math.isfinite` converts its int, which
    // raises before the later conditions are evaluated.
    if !delivered_space_heat_kwh.to_f64()?.is_finite() {
        return Err(refused());
    }
    let heating_limit_finite = heating_limit_c.to_f64()?.is_finite();
    let year_seconds = i128::try_from(outdoor_temperatures_c.len())
        .ok()
        .and_then(|count| count.checked_mul(i128::from(interval_seconds)));
    let complete_year = matches!(year_seconds, Some(31_536_000 | 31_622_400));
    if !heating_limit_finite
        || !delivered_space_heat_kwh.is_positive()
        || interval_seconds <= 0
        || !complete_year
    {
        return Err(refused());
    }
    // `all(math.isfinite(value) ...)`: in order, an int beyond the float range raises.
    for value in outdoor_temperatures_c {
        if !value.to_f64()?.is_finite() {
            return Err(refused());
        }
    }
    // `max(0.0, limit - value) * interval_seconds / 3600` per reading.
    let mut terms = Vec::with_capacity(outdoor_temperatures_c.len());
    for value in outdoor_temperatures_c {
        let below = match heating_limit_c.sub(value)? {
            // `max` keeps the first of equal values: the float 0.0 unless the int is larger.
            Number::Int(int)
                if Number::Int(int.clone()).compare_f64(0.0) == Some(Ordering::Greater) =>
            {
                Number::Int(int)
            }
            Number::Int(_) => Number::Float(0.0),
            Number::Float(float) => Number::Float(py::max(0.0, float)),
        };
        terms.push(below.mul_int(interval_seconds).div_int(3600)?);
    }
    let degree_hours = py::sum(&terms);
    if degree_hours <= 0.0 {
        return Err(Error::value("Weather has no heating degree-hours"));
    }
    delivered_space_heat_kwh.times_over(1000, degree_hours)
}
