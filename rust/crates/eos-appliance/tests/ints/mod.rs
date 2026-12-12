//! Python ints of the recordings (`py_int` and `int_of` of
//! `parity/targets/appliancehistory.py`): an int of 64 bits, else `{"kind": "bigint",
//! "text": ...}`.

#![allow(dead_code)]

use std::collections::BTreeSet;

use eos_appliance::pynum::{Int, Mask};
use eos_parity::{Error, Value};
use eos_time::pyint::BigInt;

/// The int of a recorded value.
pub fn int_of(value: &Value) -> Result<Int, Error> {
    match value {
        Value::Int(i) => Ok(Int::from(*i)),
        Value::Bool(b) => Ok(Int::from(*b)),
        Value::Map(map) if map.get("kind") == Some(&Value::Str("bigint".to_owned())) => {
            let text = value.get("text")?.as_str()?;
            let (negative, digits) = match text.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, text),
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::Value(format!("bigint {text:?}")));
            }
            Ok(Int::from(BigInt::from_ascii_digits(
                digits.as_bytes(),
                negative,
            )))
        }
        other => Err(Error::Value(format!("int {}", other.describe()))),
    }
}

/// An int as the recorder encodes it.
pub fn int_value(value: &Int) -> Value {
    match value.to_i64() {
        Some(small) => Value::Int(small),
        None => Value::map([
            ("kind", Value::Str("bigint".to_owned())),
            ("text", Value::Str(value.to_string())),
        ]),
    }
}

/// A recorded mask.
pub fn mask_of(value: &Value) -> Result<Mask, Error> {
    let int = int_of(value)?;
    Mask::from_int(&int).ok_or_else(|| Error::Value(format!("negative mask {int}")))
}

/// A mask as the recorder encodes it.
pub fn mask_value(mask: &Mask) -> Value {
    int_value(&mask.to_int())
}

/// A recorded set of masks (a list).
pub fn mask_set(value: &Value) -> Result<BTreeSet<Mask>, Error> {
    value.as_list()?.iter().map(mask_of).collect()
}

/// A set of masks as its sorted list.
pub fn masks_value(set: &BTreeSet<Mask>) -> Value {
    Value::List(set.iter().map(mask_value).collect())
}
