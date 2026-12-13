//! The functions of `akkudoktoreos/devices/heatpump.py`.
//!
//! Each function computes in the order of the Python source (the same float operations,
//! `min` and `max` with their argument order, the `ValueError` texts in the order of the
//! checks) and builds its result model as the reference builds it, with the class's
//! validation: a result that is not finite or is negative is the `ValidationError` of the
//! result model. A division whose divisor the validators rule out but a `model_construct`ed
//! instance can make 0 is `ZeroDivisionError("float division by zero")`.

use eos_numeric::py;
use eos_pydantic::value::Value;

use super::models::{
    HeatPumpDefrostSettings, HeatPumpElectricalBreakdown, HeatPumpElectricalSettings,
    HeatPumpPerformance, HeatPumpProfile, Validated, WaterHeatingCurve, WaterHeatingCurveResult,
    or_zero,
};
use eos_coremodel::error::PyError;

use crate::error::{Error, Result};

// --------------------------------------------------------------------------------------
// Weather
// --------------------------------------------------------------------------------------

// WAITING (weatherabc): `WeatherDataRecord` of `prediction/weatherabc.py` is not ported yet.
// The module reads three of its attributes; a validated record holds a float or `None` in
// each (pydantic turns ints, bools and numeric strings into floats and refuses ints beyond
// the float range). A record built by `model_construct` with an int, a bool or a string in
// one of them is not expressible here.

/// The attributes of a `WeatherDataRecord` the module reads.
pub trait WeatherRecord {
    /// `weather_temp_air` [°C].
    fn weather_temp_air(&self) -> Option<f64>;
    /// `weather_dew_point` [°C].
    fn weather_dew_point(&self) -> Option<f64>;
    /// `weather_relative_humidity` [%].
    fn weather_relative_humidity(&self) -> Option<f64>;
}

/// A weather record with the three attributes the module reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WeatherAttributes {
    /// `weather_temp_air` [°C].
    pub weather_temp_air: Option<f64>,
    /// `weather_dew_point` [°C].
    pub weather_dew_point: Option<f64>,
    /// `weather_relative_humidity` [%].
    pub weather_relative_humidity: Option<f64>,
}

impl WeatherRecord for WeatherAttributes {
    fn weather_temp_air(&self) -> Option<f64> {
        self.weather_temp_air
    }

    fn weather_dew_point(&self) -> Option<f64> {
        self.weather_dew_point
    }

    fn weather_relative_humidity(&self) -> Option<f64> {
        self.weather_relative_humidity
    }
}

// --------------------------------------------------------------------------------------
// Helpers
// --------------------------------------------------------------------------------------

/// `_finite(value, name)`: `ValueError(f"{name} must be finite")` for NaN and the
/// infinities. The arguments are floats, so the bool the reference also refuses and the int
/// it converts with `float(value)` are the caller's (the port's callers pass floats).
pub(crate) fn finite(value: f64, name: &str) -> Result<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::value(format!("{name} must be finite")))
    }
}

fn strs(values: impl IntoIterator<Item = String>) -> Value {
    Value::Tuple(values.into_iter().map(Value::Str).collect())
}

fn div(a: f64, b: f64) -> Result<f64> {
    Ok(py::true_div(a, b)?)
}

/// `max(values)` of a list of floats: the first item, replaced by each later item that is
/// greater (`>`). A NaN first item stays; a NaN later item never replaces.
///
/// # Errors
///
/// `ValueError("max() iterable argument is empty")` for no items.
pub(crate) fn max_of(values: impl IntoIterator<Item = f64>) -> Result<f64> {
    let mut values = values.into_iter();
    let Some(mut largest) = values.next() else {
        return Err(Error::Py(PyError::value(
            "max() iterable argument is empty",
        )));
    };
    for value in values {
        largest = py::max(largest, value);
    }
    Ok(largest)
}

// --------------------------------------------------------------------------------------
// The water heating curve
// --------------------------------------------------------------------------------------

/// `evaluate_water_heating_curve(curve, weather, room_target_c)`.
///
/// # Errors
///
/// `ValueError` for a missing or not finite outdoor temperature and a not finite room
/// target, `ZeroDivisionError` for a constructed curve whose design and heating limit are
/// equal, the `ValidationError` of a result that is not finite.
pub fn evaluate_water_heating_curve(
    curve: &WaterHeatingCurve,
    weather: &impl WeatherRecord,
    room_target_c: f64,
) -> Result<Validated<WaterHeatingCurveResult>> {
    let Some(outdoor) = weather.weather_temp_air() else {
        return Err(Error::value(
            "Water heating curve requires outdoor air temperature",
        ));
    };
    let outdoor = finite(outdoor, "Outdoor temperature")?;
    let target = finite(room_target_c, "Room target")?;
    let slope = div(
        curve.max_flow_temperature_c - curve.min_flow_temperature_c,
        curve.heating_limit_outdoor_temperature_c - curve.design_outdoor_temperature_c,
    )?;
    let unbounded = curve.min_flow_temperature_c
        + slope * (curve.heating_limit_outdoor_temperature_c - outdoor)
        + curve.room_target_correction_gain * (target - curve.reference_room_temperature_c);
    let bounded = py::min(
        curve.max_flow_temperature_c,
        py::max(curve.min_flow_temperature_c, unbounded),
    );
    let mut flags = vec![
        "configured_static_water_curve".to_owned(),
        "outdoor_threshold_not_a_recovery_veto".to_owned(),
    ];
    #[allow(clippy::float_cmp)]
    if bounded != unbounded {
        flags.push("flow_temperature_clamped_to_configured_bounds".to_owned());
    }
    Validated::new(vec![
        ("flow_temperature_c", Value::Float(bounded)),
        ("unbounded_flow_temperature_c", Value::Float(unbounded)),
        (
            "heating_requested",
            Value::Bool(outdoor < curve.heating_limit_outdoor_temperature_c),
        ),
        ("quality_flags", strs(flags)),
    ])
}

// --------------------------------------------------------------------------------------
// Electricity
// --------------------------------------------------------------------------------------

/// The ten microwatts of `evaluate_heat_pump_electricity`.
const POWER_TOLERANCE_W: f64 = 1e-5;

/// `evaluate_heat_pump_electricity(performance, thermal_power_w, duration_seconds, running,
/// was_running, settings)`.
///
/// The states are Rust `bool`s, so the reference's `ValueError` for a state that is not a
/// bool cannot arise.
///
/// # Errors
///
/// The `ValueError`s of the reference in its order; `ZeroDivisionError` where the hours of
/// a positive duration round to 0 (`duration_seconds` of 5e-324) or a constructed
/// performance has a COP of 0; the `ValidationError` of a breakdown that is not finite or
/// is negative.
pub fn evaluate_heat_pump_electricity(
    performance: &HeatPumpPerformance,
    thermal_power_w: f64,
    duration_seconds: f64,
    running: bool,
    was_running: bool,
    settings: &HeatPumpElectricalSettings,
) -> Result<Validated<HeatPumpElectricalBreakdown>> {
    let power = finite(thermal_power_w, "Thermal power")?;
    let duration = finite(duration_seconds, "Duration")?;
    if duration <= 0.0 || power < 0.0 {
        return Err(Error::value(
            "Duration must be positive and thermal power nonnegative",
        ));
    }
    if !performance.supported {
        return Err(Error::value(
            "Electricity accounting requires a supported performance rating",
        ));
    }
    if !running && power != 0.0 {
        return Err(Error::value(
            "An OFF heat pump must not deliver positive modelled heat",
        ));
    }
    if power > performance.max_thermal_power_w + POWER_TOLERANCE_W {
        return Err(Error::value(
            "Thermal load exceeds the rated maximum capacity",
        ));
    }
    if running
        && let Some(minimum) = performance.min_thermal_power_w
        && power < minimum - POWER_TOLERANCE_W
    {
        return Err(Error::value(
            "Running thermal load is below the known minimum modulation",
        ));
    }
    let hours = duration / 3600.0;
    let started = running && !was_running;
    let base = div(power, performance.cop)? * hours;
    let standby = or_zero(settings.standby_power_w) * hours;
    let auxiliary = if running {
        or_zero(settings.running_auxiliary_power_w) * hours
    } else {
        0.0
    };
    let mut startup = if started {
        or_zero(settings.startup_energy_wh)
    } else {
        0.0
    };
    if started && let Some(warmup) = settings.startup_warmup_seconds.filter(|w| *w != 0.0) {
        startup += warmup / 3600.0 * div(base, hours)?;
    }
    let total = base + standby + auxiliary + startup;
    let mut flags = performance.quality_flags.clone();
    if power > performance.max_thermal_power_w
        || (running
            && performance
                .min_thermal_power_w
                .is_some_and(|minimum| power < minimum))
    {
        flags.push("capacity_boundary_roundoff_tolerance_1e-5_w".to_owned());
    }
    for (name, value) in [
        ("standby_power_w", settings.standby_power_w),
        (
            "running_auxiliary_power_w",
            settings.running_auxiliary_power_w,
        ),
        ("startup_energy_wh", settings.startup_energy_wh),
    ] {
        if name == "startup_energy_wh" && settings.startup_warmup_seconds.is_some() {
            continue;
        }
        if value.is_none() {
            flags.push(format!("unmodelled_electricity:{name}"));
        }
    }
    if settings.extras_are_outside_cop {
        flags.push("configured_additional_electricity_outside_cop".to_owned());
    }
    flags.push("startup_electricity_not_assumed_delivered_heat".to_owned());
    Validated::new(vec![
        ("base_energy_wh", Value::Float(base)),
        ("standby_energy_wh", Value::Float(standby)),
        ("auxiliary_energy_wh", Value::Float(auxiliary)),
        ("startup_energy_wh", Value::Float(startup)),
        ("total_energy_wh", Value::Float(total)),
        ("mean_electric_power_w", Value::Float(div(total, hours)?)),
        ("started", Value::Bool(started)),
        ("quality_flags", strs(flags)),
    ])
}

// --------------------------------------------------------------------------------------
// Dew point and frost
// --------------------------------------------------------------------------------------

/// `calculate_dew_point(temperature_c, relative_humidity)`: the Magnus approximation.
///
/// # Errors
///
/// The `ValueError`s of the reference, and `ValueError("math domain error")` of `math.log`
/// for a humidity whose hundredth rounds to 0 (5e-324).
pub fn calculate_dew_point(temperature_c: f64, relative_humidity: f64) -> Result<f64> {
    let temperature_c = finite(temperature_c, "Temperature")?;
    let relative_humidity = finite(relative_humidity, "Relative humidity")?;
    if !(0.0 < relative_humidity && relative_humidity <= 100.0) || temperature_c <= -243.12 {
        return Err(Error::value(
            "Magnus approximation requires RH in (0,100] and temperature > -243.12",
        ));
    }
    let alpha = eos_numeric::math::log(relative_humidity / 100.0)?
        + 17.62 * temperature_c / (243.12 + temperature_c);
    if alpha >= 17.62 {
        return Err(Error::value(
            "Conditions are outside the finite Magnus approximation",
        ));
    }
    Ok(243.12 * alpha / (17.62 - alpha))
}

/// `frost_defrost_rate_per_hour(outdoor_c, relative_humidity, settings)`.
///
/// # Errors
///
/// The `ValueError`s of the reference; `ZeroDivisionError` for constructed settings whose
/// ramps have no width.
pub fn frost_defrost_rate_per_hour(
    outdoor_c: f64,
    relative_humidity: f64,
    settings: &HeatPumpDefrostSettings,
) -> Result<f64> {
    let outdoor = finite(outdoor_c, "Outdoor temperature")?;
    let humidity = finite(relative_humidity, "Relative humidity")?;
    if !(0.0..=100.0).contains(&humidity) {
        return Err(Error::value("Relative humidity must be in [0,100]"));
    }
    let (full, end) = (settings.frost_zone_full_below_c, settings.frost_zone_end_c);
    let zone = py::min(py::max(div(end - outdoor, end - full)?, 0.0), 1.0);
    let (start, top) = (
        settings.frost_humidity_gate_start_percent,
        settings.frost_humidity_gate_full_percent,
    );
    let gate = py::min(py::max(div(humidity - start, top - start)?, 0.0), 1.0);
    Ok(settings.frost_rate_per_run_hour * zone * gate)
}

/// `frost_energy_per_defrost_kwh(profile, settings)`: the configured value or 0.08 kWh per
/// kW of the profile's largest heat.
///
/// # Errors
///
/// `ValueError("max() iterable argument is empty")` for a constructed profile without
/// maximum and operating points.
pub fn frost_energy_per_defrost_kwh(
    profile: &HeatPumpProfile,
    settings: &HeatPumpDefrostSettings,
) -> Result<f64> {
    if let Some(energy) = settings.frost_energy_per_defrost_kwh {
        return Ok(energy);
    }
    let largest = max_of(
        profile
            .thermal_max_points
            .iter()
            .map(|p| p.thermal_power_w)
            .chain(profile.operating_points.iter().map(|p| p.thermal_power_w)),
    )?;
    Ok(0.08 * largest / 1000.0)
}

/// `frost_physics_skip_flag(profile, settings, humidity_available)`: why `frost_physics`
/// adds nothing, or `None` where it applies.
#[must_use]
pub fn frost_physics_skip_flag(
    profile: &HeatPumpProfile,
    settings: &HeatPumpDefrostSettings,
    humidity_available: bool,
) -> Option<&'static str> {
    match profile.cop_includes_defrost {
        Some(true) => Some("defrost_correction_skipped_already_in_cop"),
        None if !settings.allow_unknown_cop_basis => {
            Some("defrost_correction_skipped_unknown_cop_basis")
        }
        _ if !humidity_available => Some("defrost_correction_skipped_missing_humidity"),
        _ => None,
    }
}
