//! `str(value)` of Python for the `resource_id` that `accept_resource_id` puts into the
//! instruction id, with Python's errors and without recursion.
//!
//! A `resource_id` can be any value (the validator runs before the fields are validated):
//! Python's `str()` raises `ValueError` for an int beyond `sys.get_int_max_str_digits()`
//! and for a date-time whose offset `timedelta` refuses (+24:00), and `RecursionError` for
//! containers nested deeper than its C recursion limit. Containers, model instances (the
//! fields `__repr_args__` shows) and enum members (their value) are written from an
//! explicit stack, so the depth of a value does not use the stack of the thread, and an
//! int anywhere in them is checked.
//!
//! What is not written here is written by `eos-pydantic` (`Value::try_repr`,
//! `Value::try_str`): the other scalars, exceptions and the objects of `eos-pydantic-time`,
//! with their errors (`ValueError` of a date-time whose `str()` raises).
//
// WAITING: eos-pydantic: a starting count for `try_str`. `Value::try_str` raises the
// `RecursionError` where a call at the top of a script does: it writes a `str` in 9,998
// dicts; Python inside the validator writes 9,994 (`model_validate` and the validator
// take four levels). This module counts as Python inside the validator for a `str`, an int
// and the other leaves whose `repr` is no Python code (`deep_resource_id` in
// `tests/golden_control.rs`). Neither counts the frames of a leaf whose `repr` is Python
// code (an enum member, a model, a pendulum object): `LEAF_FRAMES` there.

use std::borrow::Cow;

use eos_coremodel::error::{PyError, PyResult};
use eos_pydantic::value::{Int, ModelInstance, Value};

/// `sys.get_int_max_str_digits()` of Python 3.13: the most digits `str(int)` writes.
pub const MAX_STR_DIGITS: usize = 4300;

/// The deepest nesting of containers that `str()` in `accept_resource_id` writes, measured
/// with CPython 3.13.13 in `OMBCInstruction.model_validate`: 9,994 dicts (lists, tuples)
/// around a scalar are written, 9,995 raise `RecursionError`. A non-empty set or frozenset
/// counts twice (CPython writes it through a list), so 4,997 frozensets are written.
///
/// Python's limit counts the C frames below the call too (`str()` at the top of a script
/// writes 9,998 dicts). The port counts one level for the value of an enum member and the
/// fields of a model; a leaf whose `repr` is Python code (enum members, models, pendulum
/// objects) takes more of Python's limit, and more the deeper the caller's stack is: up to
/// 6 levels below this limit (measured from the top of a script) the port writes what
/// Python refuses (`rust/PORTING.md` lists the measured ranges by kind of leaf).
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
    let steps = match value {
        Value::Str(text) => return Ok(text.clone()),
        Value::Int(int) => return int_text(int, limits),
        Value::List(_) | Value::Tuple(_) | Value::Dict(_) | Value::Set(_) | Value::FrozenSet(_) => {
            vec![Step::Value(value, 0)]
        }
        // `BaseModel.__str__`: `__repr_str__(" ")`, the fields without the class name.
        Value::Model(instance) => model_args(instance, 1, " ")?,
        // A member of a plain enum or a mixin writes `Class.NAME`, of a `StrEnum` its value
        // (a str); a date-time can raise.
        other => return other.try_str().map_err(|error| PyError::from(&error)),
    };
    let mut text = String::new();
    write_repr(&mut text, steps, limits)?;
    Ok(text)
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
    let text = Value::Int(int.clone())
        .try_repr()
        .map_err(|error| PyError::from(&error))?;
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

/// One step of [`write_repr`]: a value to write at a depth, a value computed on the way
/// (a computed field), or text.
enum Step<'a> {
    Value(&'a Value, usize),
    Owned(Value, usize),
    Text(Cow<'a, str>),
}

/// The steps of `items` at `depth`, between `open` and `close`, separated by ", ".
fn sequence<'a>(
    open: &'static str,
    items: impl Iterator<Item = &'a Value>,
    close: &'static str,
    depth: usize,
) -> Vec<Step<'a>> {
    let mut steps = vec![Step::Text(Cow::Borrowed(open))];
    for (index, item) in items.enumerate() {
        if index > 0 {
            steps.push(Step::Text(Cow::Borrowed(", ")));
        }
        steps.push(Step::Value(item, depth));
    }
    steps.push(Step::Text(Cow::Borrowed(close)));
    steps
}

/// `__repr_str__(separator)` of a model instance: `name=repr(value)` of what
/// `__repr_args__` gives, its values at `depth`. `__repr_args__` evaluates the computed
/// fields first, then gives the entries of `__dict__` that are fields with `repr`, the
/// extra and the computed fields.
///
/// # Errors
///
/// The error of a computed field.
fn model_args<'a>(
    instance: &'a ModelInstance,
    depth: usize,
    separator: &'static str,
) -> PyResult<Vec<Step<'a>>> {
    let computed = instance
        .class
        .computed
        .iter()
        .filter(|computed| computed.repr)
        .map(|computed| {
            let value = (computed.func)(instance).map_err(|error| PyError::from(&error))?;
            Ok((computed.name.as_str(), value))
        })
        .collect::<PyResult<Vec<_>>>()?;
    let mut args: Vec<(&str, Step<'a>)> = instance
        .dict
        .iter()
        .filter(|(name, _)| instance.class.field(name).is_some_and(|f| f.field.repr))
        .chain(instance.extra.iter().flatten())
        .map(|(name, value)| (name.as_str(), Step::Value(value, depth)))
        .collect();
    args.extend(
        computed
            .into_iter()
            .map(|(name, value)| (name, Step::Owned(value, depth))),
    );
    let mut steps = Vec::with_capacity(3 * args.len());
    for (index, (name, value)) in args.into_iter().enumerate() {
        if index > 0 {
            steps.push(Step::Text(Cow::Borrowed(separator)));
        }
        steps.push(Step::Text(Cow::Owned(format!("{name}="))));
        steps.push(value);
    }
    Ok(steps)
}

/// Writes the `repr` of the values of `steps` (in the order of the text) to `text`, from an
/// explicit stack, in Python's order: the first error in the order of the text is the one
/// raised.
///
/// A value at a depth holds its items, fields or enum value one deeper: a non-empty set
/// or frozenset two deeper (CPython writes it through a list). A value without items is
/// written where it stands, and `RecursionError` is raised there if its depth is beyond
/// `limits.depth`.
fn write_repr(text: &mut String, steps: Vec<Step<'_>>, limits: Limits) -> PyResult<()> {
    let mut stack: Vec<Step<'_>> = steps.into_iter().rev().collect();
    while let Some(step) = stack.pop() {
        let (value, depth) = match step {
            Step::Text(part) => {
                text.push_str(&part);
                continue;
            }
            // Only a computed field gives one: its value is written by itself (the
            // `resource_id` of an instruction is a str).
            Step::Owned(value, depth) => {
                write_repr(text, vec![Step::Value(&value, depth)], limits)?;
                continue;
            }
            Step::Value(value, depth) => (value, depth),
        };
        let inner = depth + 1;
        let steps = match value {
            Value::List(items) if !items.is_empty() => sequence("[", items.iter(), "]", inner),
            Value::Tuple(items) if items.len() == 1 => sequence("(", items.iter(), ",)", inner),
            Value::Tuple(items) if !items.is_empty() => sequence("(", items.iter(), ")", inner),
            Value::Set(items) if !items.is_empty() => sequence("{", items.iter(), "}", depth + 2),
            Value::FrozenSet(items) if !items.is_empty() => {
                sequence("frozenset({", items.iter(), "})", depth + 2)
            }
            Value::Dict(dict) if !dict.is_empty() => {
                let mut steps = vec![Step::Text(Cow::Borrowed("{"))];
                for (index, (key, item)) in dict.iter().enumerate() {
                    if index > 0 {
                        steps.push(Step::Text(Cow::Borrowed(", ")));
                    }
                    steps.push(Step::Value(key, inner));
                    steps.push(Step::Text(Cow::Borrowed(": ")));
                    steps.push(Step::Value(item, inner));
                }
                steps.push(Step::Text(Cow::Borrowed("}")));
                steps
            }
            // `Enum.__repr__`: `<Class.NAME: repr(value)>`.
            Value::Enum(member) => vec![
                Step::Text(Cow::Owned(format!(
                    "<{}.{}: ",
                    member.class.name,
                    member.name()
                ))),
                Step::Value(member.value(), inner),
                Step::Text(Cow::Borrowed(">")),
            ],
            // `BaseModel.__repr__`: `Class(` `__repr_str__(", ")` `)`.
            Value::Model(instance) => {
                let args = model_args(instance, inner, ", ")?;
                if args.is_empty() && depth > limits.depth {
                    return Err(too_deep());
                }
                let mut steps = vec![Step::Text(Cow::Owned(format!("{}(", instance.class.name)))];
                steps.extend(args);
                steps.push(Step::Text(Cow::Borrowed(")")));
                steps
            }
            leaf => {
                if depth > limits.depth {
                    return Err(too_deep());
                }
                match leaf {
                    Value::Int(int) => text.push_str(&int_text(int, limits)?),
                    other => {
                        text.push_str(&other.try_repr().map_err(|error| PyError::from(&error))?)
                    }
                }
                continue;
            }
        };
        stack.extend(steps.into_iter().rev());
    }
    Ok(())
}

fn too_deep() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded while getting the repr of an object",
    )
}

#[cfg(test)]
mod tests {
    use eos_pydantic::value::{Dict, EnumClass, EnumKind, py_set};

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
    fn ints_in_models_and_enum_values_are_checked() {
        let model = |value: Value| {
            eos_pydantic::model::model_construct(
                crate::emplan::values::power_value(),
                vec![("value".to_owned(), value)],
            )
            .expect("no factory raises")
        };
        let member = |value: Value| {
            eos_pydantic::value::EnumClass::new(
                "BigPayload",
                eos_pydantic::value::EnumKind::Plain,
                vec![("A", value)],
            )
            .member("A")
        };
        // `str(model)` writes the fields without the class, `repr` in a list with it.
        assert_eq!(
            class(python_str(&model(Value::from(99_999)), SMALL)),
            Ok("value=99999".to_owned())
        );
        assert_eq!(
            class(python_str(&list(model(Value::from(99_999))), SMALL)),
            Ok("[PowerValue(value=99999)]".to_owned())
        );
        assert_eq!(
            class(python_str(&model(Value::from(100_000)), SMALL)),
            Err("ValueError")
        );
        assert_eq!(
            class(python_str(&list(model(Value::from(100_000))), SMALL)),
            Err("ValueError")
        );
        // `str()` of a plain member writes its name only, `repr` its value too.
        assert_eq!(
            class(python_str(&member(Value::from(100_000)), SMALL)),
            Ok("BigPayload.A".to_owned())
        );
        assert_eq!(
            class(python_str(&list(member(Value::from(99_999))), SMALL)),
            Ok("[<BigPayload.A: 99999>]".to_owned())
        );
        assert_eq!(
            class(python_str(&list(member(Value::from(100_000))), SMALL)),
            Err("ValueError")
        );
        // A model's fields and an enum's value are one deeper than the model or member.
        let x = || Value::from("x");
        assert_eq!(
            class(python_str(&model(list(model(x()))), SMALL)),
            Ok("value=[PowerValue(value='x')]".to_owned())
        );
        assert_eq!(
            class(python_str(&list(model(list(model(x())))), SMALL)),
            Err("RecursionError")
        );
        assert_eq!(
            class(python_str(&list(list(member(Value::from(1)))), SMALL)),
            Ok("[[<BigPayload.A: 1>]]".to_owned())
        );
        assert_eq!(
            class(python_str(&list(list(list(member(Value::from(1))))), SMALL)),
            Err("RecursionError")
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

    #[test]
    fn mixed_sets_are_written_in_the_order_of_python() {
        // `str(set([None, 'x', b'k', 5]))` and `str(frozenset([None, 'x', b'k', 5, 'abc',
        // b'zz', 7.5]))` of Python 3.13 with PYTHONHASHSEED=0, built at run time (the set
        // display `{None, 'x', b'k', 5}` of constants writes `{None, 'x', 5, b'k'}`).
        let items = || {
            vec![
                Value::None,
                Value::from("x"),
                Value::Bytes(b"k".to_vec()),
                Value::from(5),
            ]
        };
        assert_eq!(
            python_str(&Value::Set(py_set(items())), Limits::default()).map_err(|e| e.message),
            Ok("{None, 5, 'x', b'k'}".to_owned())
        );
        let mut more = items();
        more.extend([
            Value::from("abc"),
            Value::Bytes(b"zz".to_vec()),
            Value::Float(7.5),
        ]);
        assert_eq!(
            python_str(&Value::FrozenSet(py_set(more)), Limits::default()).map_err(|e| e.message),
            Ok("frozenset({None, b'zz', 'x', 5, 7.5, b'k', 'abc'})".to_owned())
        );
    }

    #[test]
    fn an_int_enum_writes_its_value_and_an_int_mixin_its_name() {
        // `class N(enum.IntEnum): A = 8` and `class M(int, enum.Enum): A = 8` of Python 3.13:
        // `str(N.A)` is `8`, `str(M.A)` is `M.A`, `str([N.A, M.A])` is
        // `[<N.A: 8>, <M.A: 8>]`.
        let int_enum = EnumClass::new("N", EnumKind::IntEnum, vec![("A", Value::from(8))]);
        let mixin = EnumClass::new("M", EnumKind::IntMixin, vec![("A", Value::from(8))]);
        let text = |value: &Value| python_str(value, Limits::default()).map_err(|e| e.message);
        assert_eq!(text(&int_enum.member("A")), Ok("8".to_owned()));
        assert_eq!(text(&mixin.member("A")), Ok("M.A".to_owned()));
        assert_eq!(
            text(&Value::List(vec![int_enum.member("A"), mixin.member("A")])),
            Ok("[<N.A: 8>, <M.A: 8>]".to_owned())
        );
    }
}
