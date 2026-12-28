//! The functions of `akkudoktoreos/devices/heatpump.py`.
//!
//! Each function computes in the order of the Python source (the same float operations,
//! `min` and `max` with their argument order, the `ValueError` texts in the order of the
//! checks) and builds its result model as the reference builds it, with the class's
//! validation: a result that is not finite or is negative is the `ValidationError` of the
//! result model. A division whose divisor the validators rule out but a `model_construct`ed
//! instance can make 0 is `ZeroDivisionError("float division by zero")`.

use eos_numeric::py;
use eos_numeric::pyfmt::float_general;
use eos_pydantic::value::Value;

use super::models::{
    HeatPumpDefrostSettings, HeatPumpElectricalBreakdown, HeatPumpElectricalSettings,
    HeatPumpOperatingPoint, HeatPumpPerformance, HeatPumpProfile, HeatPumpThermalEstimate,
    Validated, WaterHeatingCurve, WaterHeatingCurveResult, or_zero, sort_by_float,
};
use super::pyops::{self, max_of};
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

// --------------------------------------------------------------------------------------
// Performance maps
// --------------------------------------------------------------------------------------

/// `_linear(samples, value)`: the value at `value` of the samples `(x, y)`, sorted as
/// tuples, and whether `value` lies within them (at an end only if it equals the end).
///
/// Samples with equal x are sorted by y, the smaller first: at or below the first x the
/// first sample decides, at or above the last x the last one. A NaN `value` (an
/// interpolated load of NaN) fails both end tests and `bisect_left` gives 0, so Python's
/// `samples[right - 1]` is the last sample and `samples[right]` the first: the divisor is
/// the first x minus the last x. It raises `ZeroDivisionError` when they are equal numbers
/// (one finite sample, or (1, 1), (1, 2)); otherwise the quotient is NaN, whether the
/// divisor is finite ((1, 2), (3, 4) give 1 - 3 = -2) or NaN.
///
/// # Errors
///
/// `IndexError("list index out of range")` for no samples, `ZeroDivisionError`.
pub(crate) fn linear(samples: &[(f64, f64)], value: f64) -> Result<(f64, bool)> {
    let samples = pyops::sorted_pairs(samples);
    let xs: Vec<f64> = samples.iter().map(|sample| sample.0).collect();
    let (Some(&first), Some(&last)) = (xs.first(), xs.last()) else {
        return Err(pyops::index_error());
    };
    #[allow(clippy::float_cmp)]
    if value <= first {
        return Ok((samples[0].1, value == first));
    }
    #[allow(clippy::float_cmp)]
    if value >= last {
        return Ok((samples[samples.len() - 1].1, value == last));
    }
    let right = pyops::bisect_left(&xs, value);
    let Some(&at) = xs.get(right) else {
        return Err(pyops::index_error());
    };
    #[allow(clippy::float_cmp)]
    if at == value {
        return Ok((samples[right].1, true));
    }
    let (x0, y0) = samples[right.checked_sub(1).unwrap_or(samples.len() - 1)];
    let (x1, y1) = samples[right];
    Ok((y0 + div((y1 - y0) * (value - x0), x1 - x0)?, true))
}

/// `_map_value(points, outdoor, delivery)` of points `(delivery, outdoor, value)`: the
/// slices by delivery temperature (a dict in the order of first sight; 0.0 and -0.0 are one
/// key, each NaN a key of its own), interpolated along the outdoor axis and then between the
/// two enclosing delivery levels, clamped (and not supported) outside them.
fn map_value(
    points: impl IntoIterator<Item = (f64, f64, f64)>,
    outdoor: f64,
    delivery: f64,
) -> Result<(f64, bool)> {
    let mut keys: Vec<f64> = Vec::new();
    let mut slices: Vec<Vec<(f64, f64)>> = Vec::new();
    for (point_delivery, point_outdoor, value) in points {
        #[allow(clippy::float_cmp)]
        match keys.iter().position(|key| *key == point_delivery) {
            Some(index) => slices[index].push((point_outdoor, value)),
            None => {
                keys.push(point_delivery);
                slices.push(vec![(point_outdoor, value)]);
            }
        }
    }
    // `sorted(slices)`: the keys, each with its slice (a NaN key finds its own slice by
    // identity in Python).
    let mut levels: Vec<(f64, usize)> = keys.iter().copied().zip(0..).collect();
    let _ = eos_coremodel::pysort::sort(&mut levels, |a, b| Ok(a.0 < b.0));
    let values: Vec<f64> = levels.iter().map(|level| level.0).collect();
    let right = pyops::bisect_left(&values, delivery);
    #[allow(clippy::float_cmp)]
    if right < values.len() && values[right] == delivery {
        return linear(&slices[levels[right].1], outdoor);
    }
    if right == 0 || right == values.len() {
        let level = if right == 0 {
            levels.first()
        } else {
            levels.last()
        }
        .ok_or_else(pyops::index_error)?;
        let (value, _) = linear(&slices[level.1], outdoor)?;
        return Ok((value, false));
    }
    let (low, low_slice) = levels[right - 1];
    let (high, high_slice) = levels[right];
    let (v0, supported0) = linear(&slices[low_slice], outdoor)?;
    let (v1, supported1) = linear(&slices[high_slice], outdoor)?;
    Ok((
        v0 + div((v1 - v0) * (delivery - low), high - low)?,
        supported0 && supported1,
    ))
}

/// `_source_temperature(profile, weather, value)`: the source axis of the maps, the outdoor
/// air of the weather only for an air source.
fn source_temperature(
    profile: &HeatPumpProfile,
    weather: &impl WeatherRecord,
    value: Option<f64>,
) -> Result<f64> {
    let value = match value {
        Some(value) => Some(value),
        None => {
            if !profile.heat_pump_type.starts_with("air_to_") {
                return Err(Error::value(
                    "Non-air heat pumps require explicit source inlet temperature",
                ));
            }
            weather.weather_temp_air()
        }
    };
    let Some(value) = value else {
        return Err(Error::value(
            "Heat-pump evaluation requires source temperature",
        ));
    };
    finite(value, "Source temperature")
}

fn optional(value: Option<f64>) -> Value {
    value.map_or(Value::None, Value::Float)
}

/// `evaluate_heat_pump(profile, weather, delivery_temperature_c, thermal_load_w, defrost,
/// source_temperature_c=...)`: the rating of a COP profile at a source and delivery
/// temperature, with support, missing-data and heuristic quality flags.
///
/// # Errors
///
/// The `ValueError`s of the reference in its order, the `ValueError`s of
/// [`calculate_dew_point`], `IndexError` for a constructed profile without maximum points,
/// `ZeroDivisionError`, and the `ValidationError` of a rating that is not finite.
pub fn evaluate_heat_pump(
    profile: &HeatPumpProfile,
    weather: &impl WeatherRecord,
    delivery_temperature_c: f64,
    thermal_load_w: Option<f64>,
    defrost: Option<&HeatPumpDefrostSettings>,
    source_temperature_c: Option<f64>,
) -> Result<Validated<HeatPumpPerformance>> {
    if profile.cop_points.is_empty() {
        return Err(Error::value(
            "This heat pump profile uses operating points. Use get_heat_pump_operating_points().",
        ));
    }
    let outdoor = source_temperature(profile, weather, source_temperature_c)?;
    let air_source = profile.heat_pump_type.starts_with("air_to_");
    if !air_source && defrost.is_some_and(|settings| settings.mode != "off") {
        return Err(Error::value(
            "Air frost correction cannot be applied to water or brine sources",
        ));
    }
    let delivery = finite(delivery_temperature_c, "Delivery temperature")?;
    let thermal_load = match thermal_load_w {
        Some(load) => {
            let load = finite(load, "Thermal load")?;
            if load < 0.0 {
                return Err(Error::value("Thermal load must be nonnegative"));
            }
            Some(load)
        }
        None => None,
    };
    let (cop, cop_supported) = map_value(
        profile
            .cop_points
            .iter()
            .map(|p| (p.delivery_temperature_c, p.outdoor_temperature_c, p.cop)),
        outdoor,
        delivery,
    )?;
    let capacity = |points: &[super::models::HeatPumpCapacityPoint]| {
        map_value(
            points
                .iter()
                .map(|p| {
                    (
                        p.delivery_temperature_c,
                        p.outdoor_temperature_c,
                        p.thermal_power_w,
                    )
                })
                .collect::<Vec<_>>(),
            outdoor,
            delivery,
        )
    };
    let (maximum, maximum_supported) = capacity(&profile.thermal_max_points)?;
    let (mut minimum, mut minimum_supported) = (None, true);
    let mut flags = vec![
        "constant_cop_across_modulation".to_owned(),
        format!("provenance:{}", profile.provenance.quality),
        format!(
            "electric_power_basis:{}",
            profile.provenance.electric_power_basis
        ),
    ];
    if !cop_supported {
        flags.push("cop_outside_support_clamped".to_owned());
    }
    if !maximum_supported {
        flags.push("maximum_capacity_outside_support_clamped".to_owned());
    }
    if profile.thermal_min_points.is_empty() {
        flags.push("minimum_modulation_unknown".to_owned());
    } else {
        let (value, supported) = capacity(&profile.thermal_min_points)?;
        minimum = Some(value);
        minimum_supported = supported;
        if !supported {
            flags.push("minimum_capacity_outside_support_clamped".to_owned());
        }
        if value > maximum {
            return Err(Error::value(
                "Interpolated minimum thermal power exceeds maximum",
            ));
        }
    }
    if profile.cop_includes_defrost.is_none() {
        flags.push("cop_defrost_basis_unknown".to_owned());
    }
    let mut operating_supported = true;
    if !profile.operating_points.is_empty() {
        operating_supported = false;
        flags.push("load_axis_requires_segment_planning".to_owned());
    }
    if outside_operating_range(profile, outdoor) {
        operating_supported = false;
        flags.push("outside_declared_operating_temperature_range".to_owned());
    }
    let mut dew_point = if air_source {
        weather.weather_dew_point()
    } else {
        None
    };
    let mut humidity = if air_source {
        weather.weather_relative_humidity()
    } else {
        None
    };
    if let Some(value) = dew_point {
        let value = finite(value, "Dew point")?;
        dew_point = Some(value);
        if value > outdoor + 0.5 {
            return Err(Error::value(
                "Dew point must not exceed outdoor temperature by more than 0.5 K",
            ));
        }
    } else if let Some(value) = humidity {
        let value = finite(value, "Relative humidity")?;
        humidity = Some(value);
        if value == 0.0 {
            flags.push("finite_dew_point_unavailable_at_zero_humidity".to_owned());
        } else {
            dew_point = Some(calculate_dew_point(outdoor, value)?);
            flags.push("dew_point_magnus_derived".to_owned());
        }
    }
    if let Some(value) = humidity
        && !(0.0..=100.0).contains(&finite(value, "Relative humidity")?)
    {
        return Err(Error::value("Relative humidity must be in [0,100]"));
    }
    let (mut multiplier, mut evaporator, mut rate) = (1.0, None, None);
    let default_settings;
    let settings = if let Some(settings) = defrost {
        settings
    } else {
        default_settings = HeatPumpDefrostSettings::default();
        &default_settings
    };
    if settings.mode == "html_heuristic" {
        flags.push("defrost_static_html_heuristic_not_event_prediction".to_owned());
        if profile.cop_includes_defrost == Some(true) {
            flags.push("defrost_correction_skipped_already_in_cop".to_owned());
        } else if profile.cop_includes_defrost.is_none() && !settings.allow_unknown_cop_basis {
            flags.push("defrost_correction_skipped_unknown_cop_basis".to_owned());
        } else if let (Some(minimum), Some(load), Some(humidity), Some(dew_point)) =
            (minimum, thermal_load, humidity, dew_point)
        {
            if maximum > 0.0 {
                let load_factor = py::min(1.0, load / maximum);
                let temperature = outdoor - (0.5 + 3.0 * load_factor);
                evaporator = Some(temperature);
                if load > minimum * 1.2
                    && temperature < -0.5
                    && temperature < dew_point
                    && humidity > 88.0
                    && (-4.0..=3.0).contains(&outdoor)
                {
                    multiplier = 1.0 - 0.15 * load_factor;
                    flags.push("defrost_heuristic_cop_penalty_applied".to_owned());
                }
            }
        } else {
            flags.push("defrost_correction_skipped_missing_inputs".to_owned());
        }
    } else if settings.mode == "frost_physics" {
        flags.push("defrost_frost_physics_expected_count_not_event_prediction".to_owned());
        if let Some(skip) = frost_physics_skip_flag(profile, settings, humidity.is_some()) {
            flags.push(skip.to_owned());
        } else if let Some(load) = thermal_load {
            if let Some(humidity) = humidity
                && maximum > 0.0
                && load > 0.0
            {
                let value = frost_defrost_rate_per_hour(outdoor, humidity, settings)?;
                rate = Some(value);
                let electric = div(load, cop)?;
                let extra = value * frost_energy_per_defrost_kwh(profile, settings)? * 1000.0;
                multiplier = div(electric, electric + extra)?;
                if value > 0.0 {
                    flags.push("defrost_frost_physics_electricity_added".to_owned());
                }
            }
        } else {
            flags.push("defrost_correction_skipped_missing_inputs".to_owned());
        }
    }
    let effective_cop = cop * multiplier;
    let min_electric = match minimum {
        Some(minimum) => Value::Float(div(minimum, effective_cop)?),
        None => Value::None,
    };
    let max_electric = div(maximum, effective_cop)?;
    Validated::new(vec![
        ("cop", Value::Float(effective_cop)),
        ("min_electric_power_w", min_electric),
        ("max_electric_power_w", Value::Float(max_electric)),
        ("min_thermal_power_w", optional(minimum)),
        ("max_thermal_power_w", Value::Float(maximum)),
        (
            "supported",
            Value::Bool(
                cop_supported && maximum_supported && minimum_supported && operating_supported,
            ),
        ),
        ("quality_flags", strs(flags)),
        ("dew_point_c", optional(dew_point)),
        ("estimated_evaporator_temperature_c", optional(evaporator)),
        ("defrost_multiplier", Value::Float(multiplier)),
        ("defrost_rate_per_hour", optional(rate)),
    ])
}

/// `outside_operating_range(profile, source_temperature_c)`: whether the declared operating
/// range forbids running at a source temperature.
#[must_use]
pub fn outside_operating_range(profile: &HeatPumpProfile, source_temperature_c: f64) -> bool {
    profile
        .minimum_operating_outdoor_temperature_c
        .is_some_and(|minimum| source_temperature_c < minimum)
        || profile
            .maximum_operating_outdoor_temperature_c
            .is_some_and(|maximum| source_temperature_c > maximum)
}

/// The outdoor temperatures of the points by delivery temperature, each once: the keys and
/// sets in the order of the points.
type Slices = Vec<(f64, Vec<f64>)>;

/// `slices` of `describe_rated_temperatures` for `(delivery, outdoor)` coordinates.
#[allow(clippy::float_cmp)]
fn temperature_slices(points: impl Iterator<Item = (f64, f64)>) -> Slices {
    let mut slices = Slices::new();
    for (delivery, outdoor) in points {
        let index = match slices.iter().position(|(known, _)| *known == delivery) {
            Some(index) => index,
            None => {
                slices.push((delivery, Vec::new()));
                slices.len() - 1
            }
        };
        let outdoors = &mut slices[index].1;
        if !outdoors.contains(&outdoor) {
            outdoors.push(outdoor);
        }
    }
    slices
}

/// `describe_rated_temperatures(profile)`: the temperatures a profile has performance data
/// for, as text for a message.
///
/// The coordinates are those of a validated profile: finite numbers.
#[must_use]
pub fn describe_rated_temperatures(profile: &HeatPumpProfile) -> String {
    let paired = !profile.operating_points.is_empty();
    let maps = if paired {
        vec![temperature_slices(profile.operating_points.iter().map(
            |p| (p.delivery_temperature_c, p.outdoor_temperature_c),
        ))]
    } else {
        vec![
            temperature_slices(
                profile
                    .thermal_max_points
                    .iter()
                    .map(|p| (p.delivery_temperature_c, p.outdoor_temperature_c)),
            ),
            temperature_slices(
                profile
                    .cop_points
                    .iter()
                    .map(|p| (p.delivery_temperature_c, p.outdoor_temperature_c)),
            ),
        ]
    };
    let exact = paired && profile.operating_point_interpolation == "exact";
    #[allow(clippy::float_cmp)]
    let slice = |map: &Slices, delivery: f64| {
        map.iter()
            .find(|(known, _)| *known == delivery)
            .map(|(_, outdoors)| pyops::sorted(outdoors))
    };
    let deliveries: Vec<f64> = maps[0].iter().map(|(delivery, _)| *delivery).collect();
    let mut parts = Vec::new();
    for delivery in pyops::sorted(&deliveries) {
        // The delivery temperatures that all maps have.
        let Some(outdoors) = maps
            .iter()
            .map(|map| slice(map, delivery))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let text = if exact {
            let temperatures: Vec<String> =
                outdoors[0].iter().copied().map(float_general).collect();
            format!("only exactly {}", temperatures.join(", "))
        } else {
            // Every slice has a point, and they are sorted.
            let low = outdoors.iter().map(|o| o[0]).fold(f64::MIN, f64::max);
            let high = outdoors
                .iter()
                .map(|o| o[o.len() - 1])
                .fold(f64::MAX, f64::min);
            format!("{} to {}", float_general(low), float_general(high))
        };
        parts.push(format!(
            "{text} C outdoor or source temperature at {} C delivery",
            float_general(delivery)
        ));
    }
    if parts.is_empty() {
        "no common delivery temperature of the maps".to_owned()
    } else {
        parts.join("; ")
    }
}

// --------------------------------------------------------------------------------------
// Operating points
// --------------------------------------------------------------------------------------

/// The most runs of the interpolation [`get_heat_pump_operating_points`] makes, one per
/// combination of the results of its `sorted(set(...))` calls.
const MAX_ORDER_RUNS: usize = 4096;

/// Which result of each `sorted(set(...))` call one run of the interpolation takes: the
/// runs go through every combination, depth first.
#[derive(Default)]
struct SetOrders {
    /// The result taken by each call of this run.
    taken: Vec<usize>,
    /// How many results each call of this run has.
    counts: Vec<usize>,
    /// The next call of this run.
    next: usize,
}

impl SetOrders {
    /// `sorted(set(values))`: the result this run takes.
    fn sorted_set(&mut self, values: &[f64]) -> Result<Vec<f64>> {
        let mut results = pyops::sorted_set(values)?;
        let call = self.next;
        self.next += 1;
        if call == self.taken.len() {
            self.taken.push(0);
            self.counts.push(results.len());
        }
        Ok(results.swap_remove(self.taken[call]))
    }

    /// Moves to the next combination; `false` after the last.
    fn advance(&mut self) -> bool {
        self.taken.truncate(self.next);
        self.counts.truncate(self.next);
        self.next = 0;
        while let (Some(taken), Some(&count)) = (self.taken.last_mut(), self.counts.last()) {
            if *taken + 1 < count {
                *taken += 1;
                return true;
            }
            self.taken.pop();
            self.counts.pop();
        }
        false
    }
}

/// `bracket(values, value)` of `get_heat_pump_operating_points`: the levels of
/// `sorted(set(values))` that enclose `value`, with their weights.
fn bracket(orders: &mut SetOrders, values: &[f64], value: f64) -> Result<Vec<(f64, f64)>> {
    let levels = orders.sorted_set(values)?;
    let (Some(&first), Some(&last)) = (levels.first(), levels.last()) else {
        return Ok(Vec::new());
    };
    if value < first || value > last {
        return Ok(Vec::new());
    }
    let index = pyops::bisect_left(&levels, value);
    let Some(&at) = levels.get(index) else {
        return Err(pyops::index_error());
    };
    #[allow(clippy::float_cmp)]
    if at == value {
        return Ok(vec![(value, 1.0)]);
    }
    let low = levels[index.checked_sub(1).unwrap_or(levels.len() - 1)];
    let high = at;
    let weight = div(value - low, high - low)?;
    Ok(vec![(low, 1.0 - weight), (high, weight)])
}

/// `get_heat_pump_operating_points(profile, weather, delivery_temperature_c,
/// source_temperature_c=...)`: the operating points of the source and delivery slice,
/// sorted by heat; empty without a supported slice.
///
/// An exact slice returns the profile's own points (their fields, as the struct holds
/// them). Linear interpolation builds new points at the common heat loads of the enclosing
/// slices, each validated by `HeatPumpOperatingPoint`.
///
/// # Errors
///
/// The `ValueError`s of the source and delivery temperature; `IndexError` and
/// `ZeroDivisionError` of constructed NaN points; the `ValidationError` of an interpolated
/// point that is not finite; [`Error::Unported`] where a NaN coordinate or load meets
/// numbers in a set and two orders of that set (Python's order follows the NaN's address)
/// give different results or raise differently, or where the sets are too large to try
/// every order.
pub fn get_heat_pump_operating_points(
    profile: &HeatPumpProfile,
    weather: &impl WeatherRecord,
    delivery_temperature_c: f64,
    source_temperature_c: Option<f64>,
) -> Result<Vec<HeatPumpOperatingPoint>> {
    let outdoor = source_temperature(profile, weather, source_temperature_c)?;
    let delivery = finite(delivery_temperature_c, "Delivery temperature")?;
    if outside_operating_range(profile, outdoor) {
        return Ok(Vec::new());
    }
    #[allow(clippy::float_cmp)]
    let mut exact: Vec<&HeatPumpOperatingPoint> = profile
        .operating_points
        .iter()
        .filter(|p| p.outdoor_temperature_c == outdoor && p.delivery_temperature_c == delivery)
        .collect();
    sort_by_float(&mut exact, |p| p.thermal_power_w);
    if !exact.is_empty() || profile.operating_point_interpolation == "exact" {
        return Ok(exact.into_iter().cloned().collect());
    }
    let mut orders = SetOrders::default();
    let mut found: Option<(String, Result<Vec<HeatPumpOperatingPoint>>)> = None;
    for _ in 0..MAX_ORDER_RUNS {
        let result = interpolate(profile, outdoor, delivery, &mut orders);
        if let Err(Error::Unported(message)) = result {
            return Err(Error::Unported(message));
        }
        let key = match &result {
            Ok(points) => format!("{points:?}"),
            Err(error) => format!("{}: {error}", eos_numeric::PyException::class_name(error)),
        };
        match &found {
            None => found = Some((key, result)),
            Some((first, _)) if *first != key => {
                return Err(Error::Unported(
                    "the operating points depend on the order of a set with a NaN, which \
                     follows object addresses"
                        .to_owned(),
                ));
            }
            Some(_) => {}
        }
        if !orders.advance() {
            return found.map_or_else(|| Ok(Vec::new()), |(_, result)| result);
        }
    }
    Err(Error::Unported(format!(
        "the operating points depend on the order of sets with a NaN, more than \
         {MAX_ORDER_RUNS} combinations"
    )))
}

/// The interpolation of `get_heat_pump_operating_points` for one combination of the orders
/// of its sets.
fn interpolate(
    profile: &HeatPumpProfile,
    outdoor: f64,
    delivery: f64,
    orders: &mut SetOrders,
) -> Result<Vec<HeatPumpOperatingPoint>> {
    let sinks: Vec<f64> = profile
        .operating_points
        .iter()
        .map(|p| p.delivery_temperature_c)
        .collect();
    let mut corners: Vec<(f64, Vec<&HeatPumpOperatingPoint>)> = Vec::new();
    for (sink, sink_weight) in bracket(orders, &sinks, delivery)? {
        #[allow(clippy::float_cmp)]
        let sink_points: Vec<&HeatPumpOperatingPoint> = profile
            .operating_points
            .iter()
            .filter(|p| p.delivery_temperature_c == sink)
            .collect();
        let outdoors: Vec<f64> = sink_points
            .iter()
            .map(|p| p.outdoor_temperature_c)
            .collect();
        let sources = bracket(orders, &outdoors, outdoor)?;
        if sources.is_empty() {
            return Ok(Vec::new());
        }
        for (source, source_weight) in sources {
            #[allow(clippy::float_cmp)]
            let mut points: Vec<&HeatPumpOperatingPoint> = sink_points
                .iter()
                .copied()
                .filter(|p| p.outdoor_temperature_c == source)
                .collect();
            sort_by_float(&mut points, |p| p.thermal_power_w);
            corners.push((sink_weight * source_weight, points));
        }
    }
    if corners.is_empty() {
        return Ok(Vec::new());
    }
    let first_of = |points: &Vec<&HeatPumpOperatingPoint>| {
        points
            .first()
            .map(|p| p.thermal_power_w)
            .ok_or_else(pyops::index_error)
    };
    let last_of = |points: &Vec<&HeatPumpOperatingPoint>| {
        points
            .last()
            .map(|p| p.thermal_power_w)
            .ok_or_else(pyops::index_error)
    };
    let lower = max_of(
        corners
            .iter()
            .map(|(_, points)| first_of(points))
            .collect::<Result<Vec<_>>>()?,
    )?;
    let upper = pyops::min_of(
        corners
            .iter()
            .map(|(_, points)| last_of(points))
            .collect::<Result<Vec<_>>>()?,
    )?;
    if lower > upper {
        return Ok(Vec::new());
    }
    let loads = common_loads(orders, &corners, lower, upper)?;
    let mut flags: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    flags.insert("source_delivery_interpolation_at_common_thermal_load".to_owned());
    for (_, points) in &corners {
        for point in points {
            flags.extend(point.quality_flags.iter().cloned());
        }
    }
    let mut result = Vec::with_capacity(loads.len());
    for (index, heat) in loads.into_iter().enumerate() {
        let mut terms = Vec::with_capacity(corners.len());
        for (weight, points) in &corners {
            let pairs: Vec<(f64, f64)> = points
                .iter()
                .map(|p| (p.thermal_power_w, p.electric_power_w))
                .collect();
            terms.push(weight * linear(&pairs, heat)?.0);
        }
        let point = Validated::<HeatPumpOperatingPoint>::new(vec![
            ("outdoor_temperature_c", Value::Float(outdoor)),
            ("delivery_temperature_c", Value::Float(delivery)),
            ("thermal_power_w", Value::Float(heat)),
            ("electric_power_w", Value::Float(py::sum(&terms))),
            ("point_id", Value::Str(format!("interpolated-{index}"))),
            ("source", Value::Str(profile.provenance.source.clone())),
            ("quality_flags", strs(flags.iter().cloned())),
        ])?;
        result.push(point.into_value());
    }
    Ok(result)
}

/// `sorted({lower, upper, *[heats within them]})`.
///
/// A NaN bound takes no heat within it. Two NaN bounds are one set item when they are the
/// same object: the first corner's first and last point are one point (both bounds come
/// from the first corner, because a later NaN never replaces in `max` and `min`).
fn common_loads(
    orders: &mut SetOrders,
    corners: &[(f64, Vec<&HeatPumpOperatingPoint>)],
    lower: f64,
    upper: f64,
) -> Result<Vec<f64>> {
    if lower.is_nan() && upper.is_nan() {
        let one_point = corners.first().is_some_and(|(_, points)| points.len() == 1);
        return Ok(if one_point {
            vec![lower]
        } else {
            vec![lower, upper]
        });
    }
    let mut loads = vec![lower, upper];
    for (_, points) in corners {
        for point in points {
            if lower <= point.thermal_power_w && point.thermal_power_w <= upper {
                loads.push(point.thermal_power_w);
            }
        }
    }
    orders.sorted_set(&loads)
}

// --------------------------------------------------------------------------------------
// The inverse
// --------------------------------------------------------------------------------------

/// The tolerance of `infer_thermal_power_from_electric` [W].
const INVERSE_TOLERANCE_W: f64 = 1e-8;

fn estimate(
    thermal_power_w: f64,
    flags: &std::collections::BTreeSet<String>,
) -> Result<Validated<HeatPumpThermalEstimate>> {
    Validated::new(vec![
        ("thermal_power_w", Value::Float(thermal_power_w)),
        ("quality_flags", strs(flags.iter().cloned())),
    ])
}

/// `infer_thermal_power_from_electric(profile, weather, delivery_temperature_c,
/// electric_power_w, electrical, source_temperature_c=...)`: the heat of an electrical
/// snapshot after the declared non-thermal consumption, by the fixed COP of a COP profile
/// or by inverting the exact operating-point slice.
///
/// # Errors
///
/// The `ValueError`s of the reference in its order, the errors of [`evaluate_heat_pump`] and
/// [`get_heat_pump_operating_points`], and the `ValidationError` of an estimate that is not
/// finite or is negative.
pub fn infer_thermal_power_from_electric(
    profile: &HeatPumpProfile,
    weather: &impl WeatherRecord,
    delivery_temperature_c: f64,
    electric_power_w: f64,
    electrical: &HeatPumpElectricalSettings,
    source_temperature_c: Option<f64>,
) -> Result<Validated<HeatPumpThermalEstimate>> {
    let electric = finite(electric_power_w, "Electrical power")?;
    let delivery = finite(delivery_temperature_c, "Delivery temperature")?;
    if electric < 0.0 {
        return Err(Error::value(
            "Electrical input must be nonnegative; declare idle noise upstream",
        ));
    }
    source_temperature(profile, weather, source_temperature_c)?;
    if electrical.startup_modelled() {
        return Err(Error::value(
            "Positive startup energy cannot be separated from an electrical snapshot",
        ));
    }
    let mut flags: std::collections::BTreeSet<String> = [
        "thermal_power_inferred_from_electricity_not_measured".to_owned(),
        "no_transient_or_stored_device_heat_identified".to_owned(),
        format!("provenance:{}", profile.provenance.quality),
        format!(
            "electric_power_basis:{}",
            profile.provenance.electric_power_basis
        ),
    ]
    .into_iter()
    .collect();
    for (name, value) in [
        ("standby_power_w", electrical.standby_power_w),
        (
            "running_auxiliary_power_w",
            electrical.running_auxiliary_power_w,
        ),
        ("startup_energy_wh", electrical.startup_energy_wh),
    ] {
        if name == "startup_energy_wh" && electrical.startup_warmup_seconds.is_some() {
            continue;
        }
        if value.is_none() {
            flags.insert(format!("unmodelled_electricity:{name}"));
        }
    }
    if electrical.extras_are_outside_cop
        && let Some(standby) = electrical.standby_power_w
        && electric <= standby + INVERSE_TOLERANCE_W
    {
        flags.insert("electric_snapshot_in_declared_off_standby_band".to_owned());
        return estimate(0.0, &flags);
    }
    let mut base = electric
        - or_zero(electrical.standby_power_w)
        - or_zero(electrical.running_auxiliary_power_w);
    if base < -INVERSE_TOLERANCE_W {
        return Err(Error::value(
            "Electrical input is below declared running auxiliary consumption",
        ));
    }
    if base < 0.0 {
        base = 0.0;
        flags.insert("electric_boundary_roundoff_tolerance_1e-8_w".to_owned());
    }
    if base == 0.0 {
        return Err(Error::value(
            "Zero active input requires an explicitly declared OFF/standby band",
        ));
    }
    if electrical.extras_are_outside_cop {
        flags.insert("declared_nonthermal_electricity_subtracted".to_owned());
    }
    if profile.operating_points.is_empty() {
        let performance =
            evaluate_heat_pump(profile, weather, delivery, None, None, source_temperature_c)?;
        let performance = performance.value();
        if !performance.supported {
            return Err(Error::value(
                "Thermal inference requires supported heat-pump map conditions",
            ));
        }
        let thermal = base * performance.cop;
        if thermal > performance.max_thermal_power_w + POWER_TOLERANCE_W
            || performance
                .min_thermal_power_w
                .is_some_and(|minimum| thermal < minimum - POWER_TOLERANCE_W)
        {
            return Err(Error::value(
                "Electrical snapshot is outside the supported modulation range",
            ));
        }
        flags.extend(performance.quality_flags.iter().cloned());
        flags.insert("fixed_cop_inverse_estimate_at_declared_rating".to_owned());
        return estimate(thermal, &flags);
    }
    let points = get_heat_pump_operating_points(profile, weather, delivery, source_temperature_c)?;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Err(Error::value(
            "No exact operating-point weather/delivery slice for thermal inference",
        ));
    };
    if base < first.electric_power_w - INVERSE_TOLERANCE_W
        || base > last.electric_power_w + INVERSE_TOLERANCE_W
    {
        return Err(Error::value(
            "Electrical snapshot is outside the paired operating-point support",
        ));
    }
    let bounded = py::min(last.electric_power_w, py::max(first.electric_power_w, base));
    #[allow(clippy::float_cmp)]
    if bounded != base {
        flags.insert("electric_boundary_roundoff_tolerance_1e-8_w".to_owned());
    }
    let base = bounded;
    let mut candidates: Vec<f64> = Vec::new();
    for point in &points {
        if (base - point.electric_power_w).abs() <= INVERSE_TOLERANCE_W {
            candidates.push(point.thermal_power_w);
            flags.extend(point.quality_flags.iter().cloned());
            flags.insert(format!("inverse_point:{}", point.point_id));
        }
    }
    for pair in points.windows(2) {
        let (lower, upper) = (&pair[0], &pair[1]);
        if lower.electric_power_w <= base && base <= upper.electric_power_w {
            if upper.electric_power_w - lower.electric_power_w <= INVERSE_TOLERANCE_W {
                return Err(Error::value(
                    "Ambiguous electrical plateau has different possible heat outputs",
                ));
            }
            let fraction = div(
                base - lower.electric_power_w,
                upper.electric_power_w - lower.electric_power_w,
            )?;
            candidates.push(
                lower.thermal_power_w + fraction * (upper.thermal_power_w - lower.thermal_power_w),
            );
            for point in [lower, upper] {
                flags.extend(point.quality_flags.iter().cloned());
                flags.insert(format!("inverse_point:{}", point.point_id));
            }
        }
    }
    let Some(&candidate) = candidates.first() else {
        return Err(no_unique_inverse());
    };
    if max_of(candidates.iter().copied())? - pyops::min_of(candidates.iter().copied())? > 1e-5 {
        return Err(no_unique_inverse());
    }
    flags.insert("paired_operating_points_inverse_interpolation".to_owned());
    estimate(candidate, &flags)
}

fn no_unique_inverse() -> Error {
    Error::value("Electrical snapshot has no unique supported thermal inverse")
}
