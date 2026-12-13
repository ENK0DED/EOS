//! `str(value)` of Python for the `resource_id` that `accept_resource_id` puts into the
//! instruction id, with Python's errors and without recursion.
//!
//! A `resource_id` can be any value (the validator runs before the fields are validated):
//! Python's `str()` raises `ValueError` for an int beyond `sys.get_int_max_str_digits()`
//! and for a date-time whose offset `timedelta` refuses (+24:00), and `RecursionError` for
//! containers nested deeper than its C recursion limit. The containers are written from an
//! explicit stack, so the depth of a value does not use the stack of the thread.
//!
//! What is not written here is written by `eos-pydantic` (`Value::repr`, `Value::str`): the
//! scalars, enum members, model instances, exceptions and the objects of
//! `eos-pydantic-time`. Of those only a model instance holds other values, and its `repr`
//! recurses.
//
// WAITING: eos-pydantic, eos-pydantic-time: a fallible `str()` (`Value::str` writes an int
// of any length, `objects.rs` writes "" for a date-time whose `str()` fails) and a
// stack-safe `Value`; this module writes the `resource_id` until then.

use eos_coremodel::error::{PyError, PyResult};
use eos_pydantic::value::{Int, Value};
use eos_pydantic_time::objects;

/// `sys.get_int_max_str_digits()` of Python 3.13: the most digits `str(int)` writes.
pub const MAX_STR_DIGITS: usize = 4300;

/// The deepest nesting of containers that `str()` in `accept_resource_id` writes, measured
/// with CPython 3.13.13 in `OMBCInstruction.model_validate`: 9,994 dicts (lists, tuples)
/// around a scalar are written, 9,995 raise `RecursionError`. A non-empty set or frozenset
/// counts twice (CPython writes it through a list), so 4,997 frozensets are written.
///
/// Python's limit counts the C frames below the call too (`str()` at the top of a script
/// writes 9,998 dicts), and a leaf whose `repr` is Python code takes more frames there than
/// here (measured inside 9,994 dicts: an enum member 3 or 4, a pendulum `DateTime` 6, a
/// model instance 12): near the limit the port can write what Python refuses.
pub const STR_DEPTH: usize = 9994;

/// The limits of [`python_str`]; a test passes small ones.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most digits of an int.
    pub max_str_digits: usize,
    /// The deepest nesting of containers, counted as [`STR_DEPTH`] counts it.
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_str_digits: MAX_STR_DIGITS,
            depth: STR_DEPTH,
        }
    }
}

/// `str(value)` of Python.
///
/// # Errors
///
/// `ValueError` for an int of more than `limits.max_str_digits` digits and for a date-time
/// whose `str()` raises it; `RecursionError` for containers nested deeper than
/// `limits.depth`.
pub fn python_str(value: &Value, limits: Limits) -> PyResult<String> {
    match value {
        Value::Str(text) => Ok(text.clone()),
        Value::Int(int) => int_text(int, limits),
        Value::List(_) | Value::Tuple(_) | Value::Dict(_) | Value::Set(_) | Value::FrozenSet(_) => {
            container_repr(value, limits)
        }
        Value::Ext(_) => match objects::as_datetime(value) {
            Some(datetime) => Ok(datetime.str()?),
            None => Ok(value.str()),
        },
        other => Ok(other.str()),
    }
}

/// `str(int)`: `ValueError` beyond `limits.max_str_digits` digits (the sign not counted).
fn int_text(int: &Int, limits: Limits) -> PyResult<String> {
    if let Int::Big(big) = int {
        // A lower bound of the digits (log10(2) > 0.30102) refuses a large int before it
        // is written.
        let bits = usize::try_from(big.bits()).unwrap_or(usize::MAX);
        if bits.saturating_sub(1).saturating_mul(30102) / 100_000 + 1 > limits.max_str_digits {
            return Err(too_many_digits(limits));
        }
    }
    let text = Value::Int(int.clone()).repr();
    if text.trim_start_matches('-').len() > limits.max_str_digits {
        return Err(too_many_digits(limits));
    }
    Ok(text)
}

fn too_many_digits(limits: Limits) -> PyError {
    PyError::value(format!(
        "Exceeds the limit ({} digits) for integer string conversion; use \
         sys.set_int_max_str_digits() to increase the limit",
        limits.max_str_digits
    ))
}

/// One step of [`container_repr`]: a value to write at a depth, or text.
enum Step<'a> {
    Value(&'a Value, usize),
    Text(&'static str),
}

/// `repr(value)` of the containers in `value`, from an explicit stack, in Python's order:
/// the first error in the order of the text is the one raised.
fn container_repr(value: &Value, limits: Limits) -> PyResult<String> {
    let mut text = String::new();
    let mut stack = vec![Step::Value(value, 0)];
    while let Some(step) = stack.pop() {
        let (value, depth) = match step {
            Step::Text(part) => {
                text.push_str(part);
                continue;
            }
            Step::Value(value, depth) => (value, depth),
        };
        let (open, items, close, inner): (&str, Vec<&Value>, &'static str, usize) = match value {
            Value::List(items) if !items.is_empty() => ("[", items.iter().collect(), "]", 1),
            Value::Tuple(items) if items.len() == 1 => ("(", vec![&items[0]], ",)", 1),
            Value::Tuple(items) if !items.is_empty() => ("(", items.iter().collect(), ")", 1),
            Value::Set(items) if !items.is_empty() => ("{", items.iter().collect(), "}", 2),
            Value::FrozenSet(items) if !items.is_empty() => {
                ("frozenset({", items.iter().collect(), "})", 2)
            }
            Value::Dict(dict) if !dict.is_empty() => {
                text.push('{');
                stack.push(Step::Text("}"));
                let child = depth + 1;
                let entries: Vec<_> = dict.iter().collect();
                for (index, (key, item)) in entries.into_iter().enumerate().rev() {
                    stack.push(Step::Value(item, child));
                    stack.push(Step::Text(": "));
                    stack.push(Step::Value(key, child));
                    if index > 0 {
                        stack.push(Step::Text(", "));
                    }
                }
                continue;
            }
            leaf => {
                if depth > limits.depth {
                    return Err(PyError::new(
                        "RecursionError",
                        "maximum recursion depth exceeded while getting the repr of an object",
                    ));
                }
                match leaf {
                    Value::Int(int) => text.push_str(&int_text(int, limits)?),
                    other => text.push_str(&other.repr()),
                }
                continue;
            }
        };
        text.push_str(open);
        stack.push(Step::Text(close));
        for (index, item) in items.into_iter().enumerate().rev() {
            stack.push(Step::Value(item, depth + inner));
            if index > 0 {
                stack.push(Step::Text(", "));
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use eos_pydantic::value::{Dict, py_set};

    use super::*;

    const SMALL: Limits = Limits {
        max_str_digits: 5,
        depth: 3,
    };

    fn nested(depth: usize, wrap: fn(Value) -> Value) -> Value {
        let mut value = Value::from("x");
        for _ in 0..depth {
            value = wrap(value);
        }
        value
    }

    fn list(value: Value) -> Value {
        Value::List(vec![value])
    }

    fn frozenset(value: Value) -> Value {
        Value::FrozenSet(py_set(vec![value]))
    }

    fn class(result: PyResult<String>) -> Result<String, &'static str> {
        result.map_err(|error| error.class)
    }

    #[test]
    fn ints_beyond_the_digits_raise_value_error() {
        assert_eq!(
            class(python_str(&Value::from(99_999), SMALL)),
            Ok("99999".to_owned())
        );
        assert_eq!(
            class(python_str(&Value::from(-99_999), SMALL)),
            Ok("-99999".to_owned())
        );
        assert_eq!(
            class(python_str(&Value::from(100_000), SMALL)),
            Err("ValueError")
        );
        assert_eq!(
            class(python_str(&list(Value::from(100_000)), SMALL)),
            Err("ValueError")
        );
        let message = python_str(&Value::from(100_000), SMALL).map_err(|e| e.message);
        assert_eq!(
            message,
            Err(
                "Exceeds the limit (5 digits) for integer string conversion; use \
                 sys.set_int_max_str_digits() to increase the limit"
                    .to_owned()
            )
        );
    }

    #[test]
    fn containers_deeper_than_the_depth_raise_recursion_error() {
        assert_eq!(
            class(python_str(&nested(3, list), SMALL)),
            Ok("[[['x']]]".to_owned())
        );
        assert_eq!(
            class(python_str(&nested(4, list), SMALL)),
            Err("RecursionError")
        );
        // A set or frozenset with items counts twice; an empty container is a leaf.
        assert!(python_str(&nested(1, frozenset), SMALL).is_ok());
        assert_eq!(
            class(python_str(&nested(2, frozenset), SMALL)),
            Err("RecursionError")
        );
        let empty = list(list(list(Value::List(Vec::new()))));
        assert_eq!(class(python_str(&empty, SMALL)), Ok("[[[[]]]]".to_owned()));
        // The first error in the order of the text is raised.
        let first = Value::List(vec![Value::from(100_000), nested(4, list)]);
        assert_eq!(class(python_str(&first, SMALL)), Err("ValueError"));
        let first = Value::List(vec![nested(3, list), Value::from(100_000)]);
        assert_eq!(class(python_str(&first, SMALL)), Err("RecursionError"));
    }

    /// Drops a value without recursion: `eos-pydantic` drops a `Value` recursively.
    fn dismantle(value: Value) {
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            if let Value::List(items) = value {
                stack.extend(items);
            }
        }
    }

    #[test]
    fn deep_containers_are_written_without_recursion() {
        let worker = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let deep = nested(100_000, list);
                let unlimited = Limits {
                    depth: usize::MAX,
                    ..Limits::default()
                };
                let text = python_str(&deep, unlimited).map(|text| text.len());
                let refused = class(python_str(&deep, Limits::default()));
                dismantle(deep);
                (text.map_err(|e| e.class), refused)
            })
            .expect("a thread");
        let (text, refused) = worker.join().expect("no overflow of the stack");
        assert_eq!(text, Ok(2 * 100_000 + 3));
        assert_eq!(refused, Err("RecursionError"));
    }

    #[test]
    fn containers_are_written_as_python_writes_them() {
        let mut dict = Dict::new();
        dict.insert(Value::from("a"), Value::Tuple(vec![Value::from(1)]));
        dict.insert(
            Value::Tuple(vec![Value::from(1), Value::from(2)]),
            Value::Set(Vec::new()),
        );
        dict.insert(Value::from("b"), Value::FrozenSet(Vec::new()));
        dict.insert(Value::from("c"), frozenset(Value::from(4)));
        assert_eq!(
            python_str(&Value::Dict(dict), Limits::default()).map_err(|e| e.message),
            Ok("{'a': (1,), (1, 2): set(), 'b': frozenset(), 'c': frozenset({4})}".to_owned())
        );
    }
}
