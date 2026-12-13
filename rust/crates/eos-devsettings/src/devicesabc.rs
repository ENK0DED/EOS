//! The validators and enums of `devices/devicesabc.py` that the device settings use.

use std::cmp::Ordering;
use std::sync::Arc;

use eos_pydantic::validate::FnError;
use eos_pydantic::value::{EnumClass, EnumKind, PyErrorValue, Value, py_compare};

use crate::common::{clone_deep, float_of, float_str, value_error};

/// The `(a, b)` floats of a validated `list[tuple[float, float]]` item.
fn pair(item: &Value) -> Option<(f64, f64)> {
    match item {
        Value::Tuple(pair) | Value::List(pair) if pair.len() == 2 => Some((
            float_of(&pair[0]).unwrap_or(f64::NAN),
            float_of(&pair[1]).unwrap_or(f64::NAN),
        )),
        _ => None,
    }
}

/// `validate_efficiency_curve`: at least two points, load fractions finite in \[0, 1\] and
/// strictly increasing, efficiencies finite in (0, 1\]. Returns the curve unchanged.
///
/// # Errors
///
/// `ValueError` for a curve that breaks a rule.
pub fn validate_efficiency_curve(value: &Value) -> Result<Value, FnError> {
    let points = match value {
        Value::List(points) => points,
        _ => return Ok(clone_deep(value)),
    };
    if points.len() < 2 {
        return Err(value_error(
            "An efficiency curve needs at least two points.",
        ));
    }
    let mut previous_fraction: Option<f64> = None;
    for point in points {
        let Some((fraction, efficiency)) = pair(point) else {
            return Err(value_error("An efficiency curve point is not a pair."));
        };
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return Err(value_error(format!(
                "Efficiency curve load fraction {} is outside of [0, 1].",
                float_str(fraction)
            )));
        }
        if !efficiency.is_finite() || !(0.0 < efficiency && efficiency <= 1.0) {
            return Err(value_error(format!(
                "Efficiency curve efficiency {} is outside of (0, 1].",
                float_str(efficiency)
            )));
        }
        if let Some(previous) = previous_fraction
            && fraction <= previous
        {
            return Err(value_error(format!(
                "Efficiency curve load fractions must be strictly increasing (sorted, no \
                 duplicates); got {} after {}.",
                float_str(fraction),
                float_str(previous)
            )));
        }
        previous_fraction = Some(fraction);
    }
    Ok(clone_deep(value))
}

/// `devicesabc.py:validate_soc_value_steps`: strictly ascending SoC in \]0, 100\], finite
/// amounts that are not negative and do not rise; `None` for `None` and an empty list.
///
/// # Errors
///
/// `ValueError` for a step that breaks a rule.
pub fn validate_soc_value_steps(value: &Value) -> Result<Value, FnError> {
    let steps = match value {
        Value::List(steps) if !steps.is_empty() => steps,
        _ => return Ok(Value::None),
    };
    let mut validated: Vec<(f64, f64)> = Vec::with_capacity(steps.len());
    for step in steps {
        let Some((soc_percentage, amount)) = pair(step) else {
            return Err(value_error("SoC value step is not a pair."));
        };
        if !soc_percentage.is_finite() || !(0.0 < soc_percentage && soc_percentage <= 100.0) {
            return Err(value_error(format!(
                "SoC value step state of charge {} is outside of ]0, 100].",
                float_str(soc_percentage)
            )));
        }
        if !amount.is_finite() || amount < 0.0 {
            return Err(value_error(format!(
                "SoC value step amount {} is negative or not finite.",
                float_str(amount)
            )));
        }
        if let Some(&(previous_soc, previous_amount)) = validated.last() {
            if soc_percentage <= previous_soc {
                return Err(value_error(format!(
                    "SoC value step states of charge must be strictly increasing (sorted, no \
                     duplicates); got {} after {}.",
                    float_str(soc_percentage),
                    float_str(previous_soc)
                )));
            }
            if amount > previous_amount {
                return Err(value_error(format!(
                    "SoC value step amounts must not rise with the state of charge; got {} \
                     after {}.",
                    float_str(amount),
                    float_str(previous_amount)
                )));
            }
        }
        validated.push((soc_percentage, amount));
    }
    Ok(Value::List(
        validated
            .into_iter()
            .map(|(soc, amount)| Value::Tuple(vec![Value::Float(soc), Value::Float(amount)]))
            .collect(),
    ))
}

/// `ConsumerScheduleMode(StrEnum)`: how often a home appliance runs within the horizon.
#[must_use]
pub fn consumer_schedule_mode() -> Arc<EnumClass> {
    static CLASS: std::sync::OnceLock<Arc<EnumClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_consumer_schedule_mode))
}

/// Declares the enum of [`consumer_schedule_mode`], once per process.
fn build_consumer_schedule_mode() -> Arc<EnumClass> {
    EnumClass::new(
        "ConsumerScheduleMode",
        EnumKind::StrEnum,
        vec![
            ("ONCE", Value::from("ONCE")),
            ("DAILY", Value::from("DAILY")),
        ],
    )
}

/// `ConsumerDeadlinePolicy(StrEnum)`: what happens when a deadline cannot be met.
#[must_use]
pub fn consumer_deadline_policy() -> Arc<EnumClass> {
    static CLASS: std::sync::OnceLock<Arc<EnumClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_consumer_deadline_policy))
}

/// Declares the enum of [`consumer_deadline_policy`], once per process.
fn build_consumer_deadline_policy() -> Arc<EnumClass> {
    EnumClass::new(
        "ConsumerDeadlinePolicy",
        EnumKind::StrEnum,
        vec![
            ("BEST_EFFORT", Value::from("BEST_EFFORT")),
            ("STRICT", Value::from("STRICT")),
        ],
    )
}

/// `validate_home_appliance_load_definition`: either a full explicit power profile or both
/// `consumption_wh` and `duration_h`; profile values finite and non-negative, a given
/// interval positive. The arguments are the values as Python receives them (`None` for
/// `None`): the comparisons, `len()` and `math.isnan` are Python's, so a value of another
/// type raises as in Python.
///
/// # Errors
///
/// The `ValueError` of a conflicting, incomplete or invalid definition; the `TypeError` or
/// `OverflowError` Python raises for a value of another type.
pub fn validate_home_appliance_load_definition(
    load_profile_power_w: &Value,
    load_profile_interval_seconds: &Value,
    consumption_wh: &Value,
    duration_h: &Value,
) -> Result<(), PyErrorValue> {
    let given = |value: &Value| !matches!(value, Value::None);
    let profile_given = given(load_profile_power_w);
    let fallback_partial = given(consumption_wh) || given(duration_h);
    let fallback_given = given(consumption_wh) && given(duration_h);
    if profile_given && fallback_partial {
        return Err(python_error(
            "ValueError",
            "Conflicting home appliance load definition: provide either \
             load_profile_power_w or consumption_wh together with duration_h, not both.",
        ));
    }
    if !profile_given {
        if !fallback_given {
            return Err(python_error(
                "ValueError",
                "Incomplete home appliance load definition: provide a full \
                 load_profile_power_w or both consumption_wh and duration_h.",
            ));
        }
        return Ok(());
    }
    if given(load_profile_interval_seconds) {
        let zero = Value::from(0);
        let at_most_zero = match py_compare(load_profile_interval_seconds, &zero) {
            Ok(ordering) => matches!(ordering, Some(Ordering::Less | Ordering::Equal)),
            Err(_) => {
                return Err(python_error(
                    "TypeError",
                    &format!(
                        "'<=' not supported between instances of '{}' and 'int'",
                        load_profile_interval_seconds.type_name()
                    ),
                ));
            }
        };
        if at_most_zero {
            return Err(python_error(
                "ValueError",
                "load_profile_interval_seconds must be greater than zero.",
            ));
        }
    }
    let profile = py_items(load_profile_power_w)?;
    if profile.is_empty() {
        return Err(python_error(
            "ValueError",
            "load_profile_power_w must not be empty.",
        ));
    }
    let zero = Value::from(0);
    for item in &profile {
        let not_finite = match item {
            Value::None => true,
            item => {
                let value = real_number(item)?;
                value.is_nan() || value.is_infinite()
            }
        };
        if not_finite {
            return Err(python_error(
                "ValueError",
                "load_profile_power_w must contain only finite values (no NaN or infinity).",
            ));
        }
        if matches!(py_compare(item, &zero), Ok(Some(Ordering::Less))) {
            return Err(python_error(
                "ValueError",
                "load_profile_power_w must not contain negative values.",
            ));
        }
    }
    Ok(())
}

/// A Python exception of the class and message.
fn python_error(class: &str, message: &str) -> PyErrorValue {
    PyErrorValue {
        class: class.to_owned(),
        message: message.to_owned(),
    }
}

/// The items of `for value in values` after `len(values)`: a sequence, the characters of a
/// text (a `str` or a member of a `StrEnum`), the ints of bytes, the keys of a dict.
fn py_items(values: &Value) -> Result<Vec<Value>, PyErrorValue> {
    if let Some(text) = values.as_str_like() {
        return Ok(text
            .chars()
            .map(|character| Value::from(character.to_string()))
            .collect());
    }
    match values {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Ok(items.iter().map(clone_deep).collect())
        }
        Value::Bytes(bytes) => Ok(bytes
            .iter()
            .map(|byte| Value::from(i64::from(*byte)))
            .collect()),
        Value::Dict(dict) => Ok(dict.iter().map(|(key, _)| clone_deep(key)).collect()),
        other => Err(python_error(
            "TypeError",
            &format!("object of type '{}' has no len()", other.type_name()),
        )),
    }
}

/// The float `math.isnan` takes of a value: a bool or int converted, another type a
/// `TypeError`.
fn real_number(value: &Value) -> Result<f64, PyErrorValue> {
    match value {
        Value::Float(float) => Ok(*float),
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(int) => int
            .to_f64()
            .ok_or_else(|| python_error("OverflowError", "int too large to convert to float")),
        other => Err(python_error(
            "TypeError",
            &format!("must be real number, not {}", other.type_name()),
        )),
    }
}
