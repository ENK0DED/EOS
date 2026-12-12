//! The validators of `devices/devicesabc.py` that the device settings use.

use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;

use crate::common::{float_of, float_str, value_error};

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
        _ => return Ok(value.clone()),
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
    Ok(value.clone())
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
