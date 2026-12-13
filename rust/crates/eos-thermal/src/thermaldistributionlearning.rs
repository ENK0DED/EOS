//! `thermal/thermaldistributionlearning.py`: causal bounded emitter-state observation from
//! measured room and water history.

use std::cmp::Ordering;
use std::sync::{Arc, OnceLock};

use eos_numeric::{math, py};
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Int, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

use crate::error::{Error, Result};
use crate::fields::{build, str_tuple, thermal_config};
use crate::number::{Number, saturating_i64};
use crate::quality::MeasurementSample;
use crate::thermallearning::{bisect_right, latest_measurement, measured_samples};
use crate::thermalmodels::{finite_number, thermal_model, utc_datetime};

/// `ThermalEmitterEstimate`: the estimated solid/slab temperature and its remaining
/// initial-state interval.
pub fn thermal_emitter_estimate() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let tuple_of_str = Type::tuple_of(Type::Str);
        ModelBuilder::new("ThermalEmitterEstimate")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("temperature_c", finite_number(), Field::required())
            .field("lower_temperature_c", finite_number(), Field::required())
            .field("upper_temperature_c", finite_number(), Field::required())
            .field(
                "remaining_initial_uncertainty_c",
                finite_number(),
                Field::required().ge(0),
            )
            .field("history_start", utc_datetime(), Field::required())
            .field("estimated_at", utc_datetime(), Field::required())
            .field("based_on_observed_at", utc_datetime(), Field::required())
            .field(
                "continuous_history_seconds",
                finite_number(),
                Field::required().ge(0),
            )
            .field("used_segments", Type::Int, Field::required().ge(0))
            .field("discarded_gap_segments", Type::Int, Field::required().ge(0))
            .field("quality_flags", tuple_of_str, Field::required())
            .build()
    })
}

/// The declared parameters of [`estimate_emitter_temperature`].
///
/// The real parameters are ints or floats, as Python takes them: it checks them in order
/// with `math.isfinite` (an int beyond the float range raises there), adds two int
/// conductances exactly, compares int bounds exactly and multiplies int history hours by
/// 3600 exactly; each converts where Python's arithmetic does.
#[derive(Debug, Clone, PartialEq)]
pub struct EmitterParameters {
    /// `capacity_j_per_k`.
    pub capacity_j_per_k: Number,
    /// `water_conductance_w_per_k`.
    pub water_conductance_w_per_k: Number,
    /// `room_conductance_w_per_k`.
    pub room_conductance_w_per_k: Number,
    /// `minimum_temperature_c`.
    pub minimum_temperature_c: Number,
    /// `maximum_temperature_c`.
    pub maximum_temperature_c: Number,
    /// `maximum_initial_uncertainty_c`.
    pub maximum_initial_uncertainty_c: Number,
    /// `max_age_seconds`, a Python int of any size: compared exactly, and added to the
    /// timestamps as `float(max_age_seconds)`.
    pub max_age_seconds: Int,
    /// `minimum_history_hours`.
    pub minimum_history_hours: Number,
    /// `maximum_steps`, default `20000`.
    pub maximum_steps: i64,
}

/// `maximum_steps` of [`EmitterParameters`] where the caller passes none.
pub const DEFAULT_MAXIMUM_STEPS: i64 = 20000;

/// `held(rows, times, at, until)`: the measured value held over `at..until`, `None` where
/// it is missing, invalid or older than the lease at `until`.
fn held(rows: &[MeasurementSample], times: &[f64], at: f64, until: f64, lease: f64) -> Option<f64> {
    let index = bisect_right(times, at).checked_sub(1)?;
    let value = rows[index].measured_value()?;
    if until - times[index] > lease + 1e-9 {
        return None;
    }
    Some(value)
}

/// `sorted(events)` of a set of floats: sorted, each value once (`0.0 == -0.0` keeps the
/// first).
fn sorted_events(events: Vec<f64>) -> Vec<f64> {
    let mut unique: Vec<f64> = Vec::with_capacity(events.len());
    for event in events {
        if !unique.contains(&event) {
            unique.push(event);
        }
    }
    unique.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    unique
}

/// `estimate_emitter_temperature`: integrates `Ce*dTe/dt = Gwe*(Tw-Te) + Groom*(Tr-Te)`
/// exactly for held inputs over the last continuous history. Returns the validated
/// `ThermalEmitterEstimate`.
///
/// # Errors
///
/// The `ValueError`s of the reference for invalid parameters, missing or stale inputs, a
/// history over the step budget, too short a history and an interval above its limit.
#[allow(clippy::too_many_lines)]
pub fn estimate_emitter_temperature(
    room: &[MeasurementSample],
    water: &[MeasurementSample],
    now: &DateTime,
    parameters: &EmitterParameters,
) -> Result<Value> {
    let p = parameters;
    let numbers = [
        p.capacity_j_per_k.clone(),
        p.water_conductance_w_per_k.clone(),
        p.room_conductance_w_per_k.clone(),
        p.minimum_temperature_c.clone(),
        p.maximum_temperature_c.clone(),
        p.maximum_initial_uncertainty_c.clone(),
        p.minimum_history_hours.clone(),
    ];
    // `any(...)` in order: `math.isfinite` of an int beyond the float range raises
    // `OverflowError` once the values before it are finite.
    for number in &numbers {
        if !number.to_f64()?.is_finite() {
            return Err(Error::value(
                "Emitter observer parameters must be finite real numbers",
            ));
        }
    }
    let (water_conductance, room_conductance) = (
        p.water_conductance_w_per_k.to_f64()?,
        p.room_conductance_w_per_k.to_f64()?,
    );
    let (minimum_c, maximum_c) = (
        p.minimum_temperature_c.to_f64()?,
        p.maximum_temperature_c.to_f64()?,
    );
    let max_age_seconds = saturating_i64(&p.max_age_seconds);
    if !p.capacity_j_per_k.is_positive()
        || !p.water_conductance_w_per_k.is_positive()
        || p.room_conductance_w_per_k.compare_f64(0.0) == Some(Ordering::Less)
        || p.minimum_temperature_c.compare(&p.maximum_temperature_c) != Some(Ordering::Less)
        || !p.maximum_initial_uncertainty_c.is_positive()
        || !p.minimum_history_hours.is_positive()
        || p.maximum_steps <= 0
        || max_age_seconds <= 0
    {
        return Err(Error::value(
            "Emitter observation requires positive capacity, leases and history bounds",
        ));
    }
    let room = measured_samples(room, now)?;
    let water = measured_samples(water, now)?;
    let last_room = latest_measurement(&room, now, max_age_seconds)?;
    let last_water = latest_measurement(&water, now, max_age_seconds)?;
    let room_times = room
        .iter()
        .map(MeasurementSample::timestamp)
        .collect::<Result<Vec<f64>>>()?;
    let water_times = water
        .iter()
        .map(MeasurementSample::timestamp)
        .collect::<Result<Vec<f64>>>()?;
    let start = py::max(room_times[0], water_times[0]);
    let end = now.timestamp()?;
    // `t + max_age_seconds` converts the int, beyond the float range with
    // `OverflowError`; the room samples are never empty here.
    let lease = Number::Int(p.max_age_seconds.clone()).to_f64()?;
    let mut events = vec![start, end];
    for times in [&room_times, &water_times] {
        events.extend(times.iter().copied().filter(|t| start <= *t && *t <= end));
        events.extend(
            times
                .iter()
                .map(|t| t + lease)
                .filter(|t| start <= *t && *t <= end),
        );
    }
    let ordered = sorted_events(events);
    if i64::try_from(ordered.len() - 1).unwrap_or(i64::MAX) > p.maximum_steps {
        return Err(Error::value(
            "Emitter observer history exceeds its declared step budget",
        ));
    }
    let (mut lower, mut upper) = (minimum_c, maximum_c);
    let mut known_since: Option<f64> = None;
    let (mut used, mut gaps): (i64, i64) = (0, 0);
    // The parameters are finite: their floats exist.
    let capacity = p.capacity_j_per_k.to_f64()?;
    // Two int conductances add exactly; Python converts the sum where it first divides by
    // it, in the first segment with both inputs held.
    let conductance_sum = p
        .water_conductance_w_per_k
        .add(&p.room_conductance_w_per_k)?;
    let mut conductance: Option<f64> = None;
    for pair in ordered.windows(2) {
        let (at, until) = (pair[0], pair[1]);
        let tr = held(&room, &room_times, at, until, lease);
        let tw = held(&water, &water_times, at, until, lease);
        let (Some(tr), Some(tw)) = (tr, tw) else {
            (lower, upper) = (minimum_c, maximum_c);
            known_since = None;
            used = 0;
            gaps += 1;
            continue;
        };
        if known_since.is_none() {
            known_since = Some(at);
        }
        let conductance = match conductance {
            Some(value) => value,
            None => *conductance.insert(conductance_sum.to_f64()?),
        };
        let equilibrium = (water_conductance * tw + room_conductance * tr) / conductance;
        let decay = math::exp(-conductance * (until - at) / capacity)
            .map_err(|e| Error::from_exception(&e))?;
        (lower, upper) = (
            equilibrium + (lower - equilibrium) * decay,
            equilibrium + (upper - equilibrium) * decay,
        );
        used += 1;
    }
    // `end - known_since < minimum_history_hours * 3600`: an int product is exact.
    let history = p.minimum_history_hours.mul_int(3600);
    let Some(known_since) =
        known_since.filter(|since| history.compare_f64(end - since) != Some(Ordering::Greater))
    else {
        return Err(Error::value(
            "Insufficient continuous fresh room/water history for emitter observation",
        ));
    };
    let width = upper - lower;
    if width > p.maximum_initial_uncertainty_c.to_f64()? + 1e-10 {
        return Err(Error::value(
            "Emitter initial-state uncertainty remains above the configured limit",
        ));
    }
    let temperature = (upper + lower) / 2.0;
    let within = matches!(
        p.minimum_temperature_c.compare_f64(temperature),
        Some(Ordering::Less | Ordering::Equal)
    ) && matches!(
        p.maximum_temperature_c.compare_f64(temperature),
        Some(Ordering::Greater | Ordering::Equal)
    );
    if !within {
        return Err(Error::value(
            "Observed emitter state lies outside its calibrated temperature bounds",
        ));
    }
    let history_start = to_datetime(
        &Input::Float(known_since),
        &Input::None,
        &Input::Str("UTC".into()),
        false,
        false,
    )?;
    let Formatted::Value(history_start) = history_start else {
        return Err(Error::Type("to_datetime returned text".into()));
    };
    // `min(..., key=timestamp)`: the first of the smallest.
    let based_on = if last_water.timestamp()? < last_room.timestamp()? {
        last_water.date_time.clone()
    } else {
        last_room.date_time.clone()
    };
    build(
        thermal_emitter_estimate(),
        vec![
            ("temperature_c", Value::Float(temperature)),
            ("lower_temperature_c", Value::Float(lower)),
            ("upper_temperature_c", Value::Float(upper)),
            ("remaining_initial_uncertainty_c", Value::Float(width)),
            ("history_start", from_datetime(history_start)),
            ("estimated_at", from_datetime(now.clone())),
            ("based_on_observed_at", from_datetime(based_on)),
            (
                "continuous_history_seconds",
                Value::Float(end - known_since),
            ),
            ("used_segments", Value::from(used)),
            ("discarded_gap_segments", Value::from(gaps)),
            (
                "quality_flags",
                str_tuple(&[
                    "emitter_state_is_estimated_not_measured",
                    "initial_interval_from_declared_temperature_bounds",
                    "initial_state_uncertainty_only_not_sensor_or_parameter_error",
                    "exact_causal_zero_order_hold_between_source_events",
                ]),
            ),
        ],
    )
}
