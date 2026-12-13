//! `thermal/thermalcomfort.py`: runtime comfort requirements from presence estimates and
//! explicit comfort windows, never a fixed calendar.
//!
//! The functions take the model instances the reference takes (`ThermalComfortBand`,
//! `TemperatureInterval`, `PresenceEstimate`) and read their fields as Python reads the
//! attributes, so an instance that `model_construct` filled with other values behaves as
//! in the reference: Python's comparisons, `max`, `min` and truth values, and the
//! validation of every band built from them. A result that the reference returns as one of
//! its arguments is a clone of it.

use eos_pydantic::value::{CompareOp, Value};
use eos_pydantic_time::objects::as_datetime;

use crate::error::{Error, Result};
use crate::fields::build;
use crate::presence::no_tzinfo;
use crate::pyops::{add, add_seconds, attribute, compare, equals, py_max, py_min, truth};
use crate::thermalabsences::instant;
use crate::thermalmodels::thermal_comfort_band;

/// The protection minimum while a reported absence runs and the zone configures neither an
/// absence band nor an absence minimum (`DEFAULT_ABSENCE_MINIMUM_C`).
pub const DEFAULT_ABSENCE_MINIMUM_C: f64 = 14.0;

/// The most quarter-hours `comfort_bands_from_presence` converts.
const MAX_SLOTS: usize = 288;

/// `ThermalComfortBand(min_temperature_c=..., target_temperature_c=..., max_temperature_c=...)`.
fn band(min: Value, target: Value, max: Value) -> Result<Value> {
    build(
        thermal_comfort_band(),
        vec![
            ("min_temperature_c", min),
            ("target_temperature_c", target),
            ("max_temperature_c", max),
        ],
    )
}

/// The three temperatures of a band, as attributes.
fn temperatures(instance: &Value) -> Result<(Value, Value, Value)> {
    Ok((
        attribute(instance, "min_temperature_c")?.clone(),
        attribute(instance, "target_temperature_c")?.clone(),
        attribute(instance, "max_temperature_c")?.clone(),
    ))
}

/// `value.timestamp()`.
fn timestamp(value: &Value) -> Result<f64> {
    match as_datetime(value) {
        Some(dt) => Ok(dt.timestamp()?),
        None => Err(Error::Other {
            class: "AttributeError",
            message: format!(
                "'{}' object has no attribute 'timestamp'",
                value.type_name()
            ),
        }),
    }
}

/// `apply_comfort_windows(starts, baseline, windows)`: the band of each slot start, the
/// first window that holds it (`start <= slot < end`) as a new `ThermalComfortBand`, else
/// the baseline band.
///
/// # Errors
///
/// `ValueError` for a baseline of another length, windows out of order or overlapping, a
/// window bound off the quarter-hour; the `TypeError` of comparing date-times of mixed
/// awareness; the `ValidationError` of a band.
pub fn apply_comfort_windows(
    starts: &[Value],
    baseline: &[Value],
    windows: &[Value],
) -> Result<Vec<Value>> {
    if starts.len() != baseline.len() {
        return Err(Error::value(
            "Comfort baseline and horizon must have the same length",
        ));
    }
    for pair in windows.windows(2) {
        if compare(
            attribute(&pair[0], "end_datetime")?,
            attribute(&pair[1], "start_datetime")?,
            CompareOp::Gt,
        )? {
            return Err(Error::value(
                "Comfort windows must be ordered and non-overlapping",
            ));
        }
    }
    for window in windows {
        for name in ["start_datetime", "end_datetime"] {
            if timestamp(attribute(window, name)?)? % 900.0 != 0.0 {
                return Err(Error::value(
                    "Comfort windows must align with quarter-hour boundaries",
                ));
            }
        }
    }
    let mut output = Vec::with_capacity(starts.len());
    for (start, default) in starts.iter().zip(baseline) {
        let mut chosen = None;
        for window in windows {
            if compare(attribute(window, "start_datetime")?, start, CompareOp::Le)?
                && compare(start, attribute(window, "end_datetime")?, CompareOp::Lt)?
            {
                chosen = Some(window);
                break;
            }
        }
        output.push(match chosen {
            None => default.clone(),
            Some(window) => {
                let (min, target, max) = temperatures(window)?;
                band(min, target, max)?
            }
        });
    }
    Ok(output)
}

/// `estimate.require_comfort or estimate.source == "unknown"`.
fn requires_comfort(estimate: &Value) -> Result<bool> {
    Ok(truth(attribute(estimate, "require_comfort")?)
        || equals(attribute(estimate, "source")?, &Value::from("unknown"))?)
}

/// `comfort_bands_from_presence(estimates, occupied, unoccupied, *, preheat_seconds,
/// allow_warm_coasting, reported_absence)`: one band per quarter-hour estimate.
///
/// A slot that requires comfort (or whose source is `"unknown"`) gets `occupied`. Another
/// slot gets the absence band (`unoccupied`, with the occupied maximum when
/// `allow_warm_coasting`; `reported_absence` for a slot of a reported absence), or a warm-up
/// band (the absence minimum, the occupied target, the larger maximum) when a slot that
/// requires comfort starts within `preheat_seconds`. Without any absence band every slot
/// gets `occupied`.
///
/// `preheat_seconds` must be an `int` (no bool) and `allow_warm_coasting` a `bool`, as the
/// reference checks their types.
///
/// # Errors
///
/// `ValueError` for a lead that is no nonnegative int, a coasting flag that is no bool,
/// more than 288 estimates or estimates that are not contiguous quarter-hours; the
/// `OverflowError` of a lead beyond the date range; the `ValidationError` of a band.
pub fn comfort_bands_from_presence(
    estimates: &[Value],
    occupied: &Value,
    unoccupied: Option<&Value>,
    preheat_seconds: &Value,
    allow_warm_coasting: &Value,
    reported_absence: Option<&Value>,
) -> Result<Vec<Value>> {
    let preheat = match preheat_seconds {
        Value::Int(int) if !compare(preheat_seconds, &Value::from(0), CompareOp::Lt)? => int,
        _ => {
            return Err(Error::value(
                "Heating lead must be a nonnegative integer number of seconds",
            ));
        }
    };
    let Value::Bool(coasting) = allow_warm_coasting else {
        return Err(Error::value(
            "Warm coasting requires an explicit boolean declaration",
        ));
    };
    let horizon_error =
        || Error::value("Comfort conversion requires at most 288 contiguous quarter-hours");
    if estimates.len() > MAX_SLOTS {
        return Err(horizon_error());
    }
    let mut starts = Vec::with_capacity(estimates.len());
    for estimate in estimates {
        let date_time = attribute(estimate, "date_time")?;
        let dt = as_datetime(date_time).ok_or_else(|| no_tzinfo(date_time))?;
        starts.push(instant(dt)?);
    }
    for pair in starts.windows(2) {
        if pair[1].sub_dt(&pair[0])?.total_seconds() != 900.0 {
            return Err(horizon_error());
        }
    }
    if unoccupied.is_none() && reported_absence.is_none() {
        return Ok(estimates.iter().map(|_| occupied.clone()).collect());
    }
    let absence_band = match unoccupied {
        None => None,
        Some(unoccupied) if *coasting => {
            let (min, target, max) = temperatures(unoccupied)?;
            let occupied_max = attribute(occupied, "max_temperature_c")?;
            Some(band(min, target, py_max(&max, &[occupied_max])?)?)
        }
        Some(unoccupied) => Some(unoccupied.clone()),
    };
    let mut output = Vec::with_capacity(estimates.len());
    for (i, (estimate, start)) in estimates.iter().zip(&starts).enumerate() {
        let end = add_seconds(start, preheat)?;
        if requires_comfort(estimate)? {
            output.push(occupied.clone());
            continue;
        }
        let reported = match reported_absence {
            Some(_) => equals(
                attribute(estimate, "source")?,
                &Value::from("reported_absence"),
            )?,
            None => false,
        };
        let (slot_unoccupied, slot_absence) = if reported {
            (reported_absence, reported_absence)
        } else {
            (unoccupied, absence_band.as_ref())
        };
        let (Some(slot_unoccupied), Some(slot_absence)) = (slot_unoccupied, slot_absence) else {
            output.push(occupied.clone());
            continue;
        };
        let mut required_later = false;
        for (later, later_start) in estimates[i..].iter().zip(&starts[i..]) {
            if later_start.py_cmp(&end)? != std::cmp::Ordering::Greater && requires_comfort(later)?
            {
                required_later = true;
                break;
            }
        }
        output.push(if required_later {
            let min = attribute(slot_unoccupied, "min_temperature_c")?.clone();
            let target = attribute(occupied, "target_temperature_c")?.clone();
            let max = py_max(
                attribute(slot_unoccupied, "max_temperature_c")?,
                &[attribute(occupied, "max_temperature_c")?],
            )?;
            band(min, target, max)?
        } else {
            slot_absence.clone()
        });
    }
    Ok(output)
}

/// `reported_absence_band(occupied, unoccupied, minimum_temperature_c)`: the band while a
/// reported absence runs. The minimum is `minimum_temperature_c`, else the zone's absence
/// band, else [`DEFAULT_ABSENCE_MINIMUM_C`], never above the occupied minimum.
/// `minimum_temperature_c` is `Value::None` for none.
///
/// # Errors
///
/// The `TypeError` of comparing or adding values of other types; the `ValidationError` of
/// the band.
pub fn reported_absence_band(
    occupied: &Value,
    unoccupied: Option<&Value>,
    minimum_temperature_c: &Value,
) -> Result<Value> {
    if let (Some(unoccupied), Value::None) = (unoccupied, minimum_temperature_c) {
        return Ok(unoccupied.clone());
    }
    let floor = match minimum_temperature_c {
        Value::None => Value::Float(DEFAULT_ABSENCE_MINIMUM_C),
        value => value.clone(),
    };
    let minimum = py_min(attribute(occupied, "min_temperature_c")?, &[&floor])?;
    if let Some(unoccupied) = unoccupied {
        let target = py_max(&minimum, &[attribute(unoccupied, "target_temperature_c")?])?;
        let max = py_max(&minimum, &[attribute(unoccupied, "max_temperature_c")?])?;
        return band(minimum, target, max);
    }
    let point_three = Value::Float(0.3);
    let target = add(&minimum, &point_three)?;
    let max = py_max(
        &add(&minimum, &point_three)?,
        &[attribute(occupied, "target_temperature_c")?],
    )?;
    band(minimum, target, max)
}
