//! `thermal/thermaldiagnostics.py`: explicit component diagnostics without changing planner
//! inputs or controls.
//!
//! The dew point is `calculate_dew_point` of `devices/heatpump.py`, ported here with its
//! `_finite` check because no heat-pump crate exists yet; it moves there with the device.

use std::cmp::Ordering;

use eos_numeric::math;
use eos_pydantic::value::{Dict, Int, Value, py_compare};

use crate::error::{Error, Result};

/// `_finite(value, name)` of `devices/heatpump.py`: `float(value)` of a finite real number.
fn finite(value: &Value, name: &str) -> Result<f64> {
    let number = match value {
        Value::Bool(_) => None,
        Value::Int(int) => Some(int.to_f64().ok_or_else(|| Error::Other {
            class: "OverflowError",
            message: "int too large to convert to float".into(),
        })?),
        Value::Float(float) => Some(*float),
        other => {
            return Err(Error::Type(format!(
                "must be real number, not {}",
                other.type_name()
            )));
        }
    };
    match number {
        Some(number) if number.is_finite() => Ok(number),
        _ => Err(Error::value(format!("{name} must be finite"))),
    }
}

/// `calculate_dew_point` of `devices/heatpump.py`: the Magnus liquid-water approximation in
/// degrees Celsius.
///
/// # Errors
///
/// `ValueError` for values that are not finite, a humidity outside (0, 100], a temperature
/// at or below -243.12 °C and conditions outside the finite approximation; `TypeError` for
/// values that are not numbers.
pub fn calculate_dew_point(temperature_c: &Value, relative_humidity: &Value) -> Result<f64> {
    let temperature_c = finite(temperature_c, "Temperature")?;
    let relative_humidity = finite(relative_humidity, "Relative humidity")?;
    if !(0.0 < relative_humidity && relative_humidity <= 100.0) || temperature_c <= -243.12 {
        return Err(Error::value(
            "Magnus approximation requires RH in (0,100] and temperature > -243.12",
        ));
    }
    let log = math::log(relative_humidity / 100.0).map_err(|e| Error::from_exception(&e))?;
    let alpha = log + 17.62 * temperature_c / (243.12 + temperature_c);
    if alpha >= 17.62 {
        return Err(Error::value(
            "Conditions are outside the finite Magnus approximation",
        ));
    }
    Ok(243.12 * alpha / (17.62 - alpha))
}

/// `0 < humidity <= 100` of Python.
fn humidity_in_range(humidity: &Value) -> Result<bool> {
    let zero = Value::Int(Int::Small(0));
    let above_zero = py_compare(&zero, humidity).map_err(|_| {
        Error::Type(format!(
            "'<' not supported between instances of 'int' and '{}'",
            humidity.type_name()
        ))
    })?;
    if above_zero != Some(Ordering::Less) {
        return Ok(false);
    }
    let hundred = Value::Int(Int::Small(100));
    let at_most = py_compare(humidity, &hundred).map_err(|_| {
        Error::Type(format!(
            "'<=' not supported between instances of '{}' and 'int'",
            humidity.type_name()
        ))
    })?;
    Ok(matches!(at_most, Some(Ordering::Less | Ordering::Equal)))
}

/// `row.get(key)`.
fn get(row: &Dict, key: &str) -> Value {
    row.get_str(key).cloned().unwrap_or(Value::None)
}

/// A dict of str keys in the given order.
fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `planning_components`: exposes the weather provenance and distinguishes the effective heat
/// gain from a COP.
///
/// # Errors
///
/// The errors of [`calculate_dew_point`] and the `TypeError` of a humidity Python does not
/// compare with `0`.
pub fn planning_components(
    mode: &str,
    model: &Value,
    weather: &[Dict],
    maximum_w: &Value,
    minimum_w: &Value,
    distribution: &str,
) -> Result<Value> {
    let mut points = Vec::with_capacity(weather.len());
    for row in weather {
        let temperature = get(row, "weather_temp_air");
        let humidity = get(row, "weather_relative_humidity");
        let mut dew = get(row, "weather_dew_point");
        let mut origin = if matches!(dew, Value::None) {
            "unavailable"
        } else {
            "weather_provider"
        };
        if matches!(dew, Value::None)
            && !matches!(temperature, Value::None)
            && !matches!(humidity, Value::None)
            && humidity_in_range(&humidity)?
        {
            dew = Value::Float(calculate_dew_point(&temperature, &humidity)?);
            origin = "magnus_from_forecast_temperature_and_humidity";
        }
        points.push(dict(vec![
            ("date_time", get(row, "date_time")),
            ("outdoor_temperature_c", temperature),
            ("relative_humidity_percent", humidity),
            ("dew_point_c", dew),
            ("dew_point_source", Value::from(origin)),
        ]));
    }
    let effective = mode == "effective_electric";
    let defrost = dict(vec![
        ("separate_source_model_available", Value::Bool(!effective)),
        (
            "status",
            Value::from(if effective {
                "not_separately_modelled"
            } else {
                "see_source_performance"
            }),
        ),
        (
            "reason",
            Value::from(if effective {
                "Effective electric-to-room gain; no separate COP or defrost multiplier"
            } else {
                "Use source_horizon performance flags for actual per-slot correction"
            }),
        ),
        ("event_prediction_available", Value::Bool(false)),
        ("evaporator_temperature_measured", Value::Bool(false)),
    ]);
    Ok(dict(vec![
        ("mode", Value::from(mode)),
        ("model_parameters", model.clone()),
        ("source_electric_minimum_w", minimum_w.clone()),
        ("source_electric_maximum_w", maximum_w.clone()),
        ("distribution", Value::from(distribution)),
        ("weather", Value::List(points)),
        ("defrost", defrost),
        (
            "cop_separately_identified",
            if effective {
                Value::Bool(false)
            } else {
                Value::None
            },
        ),
        ("power_plan_is_measured", Value::Bool(false)),
        ("temperature_plan_is_measured", Value::Bool(false)),
    ]))
}
