//! `akkudoktoreos/utils/stringutil.py`: `str2bool`.

use eos_pydantic::value::Value;
use eos_time::pystr;

use crate::error::{PyError, PyResult};

/// `str2bool(value)`: a bool as it is, a str (or a member of a str enum) by its stripped,
/// lower-cased text (`yes y true t 1 on`, `no n false f 0 off`).
///
/// # Errors
///
/// `ValueError: Invalid boolean value: <str(value)>` for any other value.
pub fn str2bool(value: &Value) -> PyResult<bool> {
    if let Value::Bool(flag) = value {
        return Ok(*flag);
    }
    if let Some(text) = value.as_str_like() {
        let normalized = pystr::lower(pystr::strip(text));
        if ["yes", "y", "true", "t", "1", "on"].contains(&normalized.as_str()) {
            return Ok(true);
        }
        if ["no", "n", "false", "f", "0", "off"].contains(&normalized.as_str()) {
            return Ok(false);
        }
    }
    Err(PyError::value(format!(
        "Invalid boolean value: {}",
        value.str()
    )))
}
