//! `value[key]` and `float(value)` of decoded JSON, with the exceptions of Python. The
//! providers log them for an entry they skip.

use crate::error::{DataError, Result};
use eos_pydantic::value::{Int, Value};

/// `value[key]`.
///
/// # Errors
///
/// `KeyError` of a dict without the key, `TypeError` of a value that is no dict.
pub fn item<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    match value {
        Value::Dict(dict) => dict
            .get(&Value::Str(key.into()))
            .ok_or_else(|| DataError::new("KeyError", key)),
        Value::List(_) => Err(DataError::type_error(
            "list indices must be integers or slices, not str",
        )),
        Value::Str(_) => Err(DataError::type_error(
            "string indices must be integers, not 'str'",
        )),
        other => Err(DataError::type_error(format!(
            "'{}' object is not subscriptable",
            other.type_name()
        ))),
    }
}

/// `float(value)`.
///
/// # Errors
///
/// `ValueError` of a text that is no number, `OverflowError` of an int beyond the floats,
/// `TypeError` of any other value.
pub fn float(value: &Value) -> Result<f64> {
    match value {
        Value::Float(f) => Ok(*f),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        #[allow(clippy::cast_precision_loss)]
        Value::Int(Int::Small(i)) => Ok(*i as f64),
        Value::Int(Int::Big(big)) => {
            // Correctly rounded, as `float(int)`.
            let f: f64 = big.to_string().parse().unwrap_or(f64::INFINITY);
            if f.is_infinite() {
                return Err(DataError::new(
                    "OverflowError",
                    "int too large to convert to float",
                ));
            }
            Ok(f)
        }
        Value::Str(text) => Ok(eos_time::pystr::float(text)?),
        other => Err(DataError::type_error(format!(
            "float() argument must be a string or a real number, not '{}'",
            other.type_name()
        ))),
    }
}
