//! Python's operations on the fields of model instances, for the functions that read
//! instances as the reference reads attributes: an instance that `model_construct` or an
//! assignment filled with other values behaves as in the reference.

use std::cmp::Ordering;

use eos_pydantic::value::{CompareOp, Int, Value, try_py_compare, try_py_eq};
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::{DateTime, Units};
use eos_time::timedelta::Num;

use crate::error::{Error, Result};
use crate::fields::get;
use crate::number::Number;

/// The attribute `name` of an instance, or the `AttributeError` of reading it.
pub(crate) fn attribute<'a>(instance: &'a Value, name: &str) -> Result<&'a Value> {
    get(instance, name).ok_or_else(|| Error::Other {
        class: "AttributeError",
        message: format!(
            "'{}' object has no attribute '{name}'",
            instance.type_name()
        ),
    })
}

/// `a <op> b` as Python evaluates it; two date-times by their instants, a naive and an
/// aware one with the `TypeError` of Python.
pub(crate) fn compare(a: &Value, b: &Value, op: CompareOp) -> Result<bool> {
    if let (Some(x), Some(y)) = (as_datetime(a), as_datetime(b)) {
        let order = x.py_cmp(y)?;
        return Ok(match op {
            CompareOp::Lt => order == Ordering::Less,
            CompareOp::Le => order != Ordering::Greater,
            CompareOp::Gt => order == Ordering::Greater,
            CompareOp::Ge => order != Ordering::Less,
        });
    }
    try_py_compare(a, b, op).map_err(|e| Error::raised(&e))
}

/// `a == b` as Python evaluates it; a naive and an aware date-time are unequal.
pub(crate) fn equals(a: &Value, b: &Value) -> Result<bool> {
    if let (Some(x), Some(y)) = (as_datetime(a), as_datetime(b)) {
        return Ok(x.eq(y)?);
    }
    try_py_eq(a, b).map_err(|e| Error::raised(&e))
}

/// `max(first, *rest)`: an item replaces the maximum where `item > maximum`, so the first
/// of equal values wins.
pub(crate) fn py_max(first: &Value, rest: &[&Value]) -> Result<Value> {
    let mut best = first;
    for item in rest {
        if compare(item, best, CompareOp::Gt)? {
            best = item;
        }
    }
    Ok(best.clone())
}

/// `min(first, *rest)`: an item replaces the minimum where `item < minimum`.
pub(crate) fn py_min(first: &Value, rest: &[&Value]) -> Result<Value> {
    let mut best = first;
    for item in rest {
        if compare(item, best, CompareOp::Lt)? {
            best = item;
        }
    }
    Ok(best.clone())
}

/// `bool(value)` for the values a model field holds (an instance is true).
pub(crate) fn truth(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(flag) => *flag,
        Value::Int(Int::Small(int)) => *int != 0,
        Value::Int(Int::Big(_)) => true,
        Value::Float(float) => *float != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::Bytes(bytes) => !bytes.is_empty(),
        Value::List(items) | Value::Tuple(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// The number of an operand of `+` or `-`: an int, a float or a bool (an int).
fn operand(value: &Value, symbol: char, other: &Value) -> Result<Number> {
    match value {
        Value::Float(float) => Ok(Number::Float(*float)),
        Value::Int(int) => Ok(Number::Int(int.clone())),
        Value::Bool(flag) => Ok(Number::Int(Int::Small(i64::from(*flag)))),
        _ => Err(Error::Type(format!(
            "unsupported operand type(s) for {symbol}: '{}' and '{}'",
            value.type_name(),
            other.type_name()
        ))),
    }
}

fn number_value(number: Number) -> Value {
    match number {
        Number::Int(int) => Value::Int(int),
        Number::Float(float) => Value::Float(float),
    }
}

/// `a + b`.
pub(crate) fn add(a: &Value, b: &Value) -> Result<Value> {
    let (x, y) = (operand(a, '+', b)?, operand(b, '+', a)?);
    Ok(number_value(x.add(&y)?))
}

/// `start.add(seconds=seconds)` of pendulum for an `int` of any size: beyond 64 bits
/// pendulum's `add_duration` takes the sign with `math.copysign` (which converts to a
/// float), then a C int.
pub(crate) fn add_seconds(start: &DateTime, seconds: &Int) -> Result<DateTime> {
    let seconds = match seconds {
        Int::Small(small) => *small,
        Int::Big(big) => {
            let overflow = Number::Int(Int::Big(big.clone())).to_f64().is_err();
            return Err(Error::Other {
                class: "OverflowError",
                message: if overflow {
                    "int too large to convert to float"
                } else {
                    "Python int too large to convert to C int"
                }
                .to_owned(),
            });
        }
    };
    Ok(start.add(&Units {
        seconds: Num::Int(seconds),
        ..Units::default()
    })?)
}
