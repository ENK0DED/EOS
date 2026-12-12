//! `json.dumps` with objects the recorder cannot write into a golden file (functions,
//! `default` functions that return their argument): the expected results are those
//! CPython 3.13 printed for the same calls (`rust/PORTING.md`, "check_circular").

use std::cell::Cell;

use eos_coremodel::error::PyError;
use eos_coremodel::pydantic;
use eos_coremodel::pyjson::{self, DumpsOptions, JsonDefault};
use eos_pydantic::value::{Dict, PyErrorValue, Value};

/// `ValueError("bad")`: not equal to a copy of itself.
fn bad() -> Value {
    Value::Exception(PyErrorValue {
        class: "ValueError".to_owned(),
        message: "bad".to_owned(),
    })
}

/// `frozenset({float("nan")})`: not equal to a copy of itself either.
fn nan_set() -> Value {
    Value::FrozenSet(vec![Value::Float(f64::NAN)])
}

fn dict(pairs: Vec<(Value, Value)>) -> Value {
    let mut dict = Dict::new();
    for (key, value) in pairs {
        dict.insert(key, value);
    }
    Value::Dict(dict)
}

fn outcome(result: Result<String, PyError>) -> String {
    match result {
        Ok(text) => format!("ok {text}"),
        Err(error) => format!("{}: {}", error.class, error.message),
    }
}

#[test]
fn a_default_returning_its_argument_is_circular_after_one_call() {
    for argument in [bad(), nan_set()] {
        for wrap in [false, true] {
            let calls = Cell::new(0);
            let default = |_: &Value| {
                calls.set(calls.get() + 1);
                if calls.get() > 1 {
                    return Err(PyError::new("LookupError", "called twice"));
                }
                Ok(if wrap {
                    Value::List(vec![pyjson::argument()])
                } else {
                    pyjson::argument()
                })
            };
            let options = DumpsOptions {
                default: JsonDefault::Function(&default),
                ..DumpsOptions::default()
            };
            assert_eq!(
                outcome(pyjson::dumps(&argument, &options)),
                "ValueError: Circular reference detected"
            );
            assert_eq!(calls.get(), 1);
        }
    }
}

#[test]
fn without_check_circular_default_is_called_again_with_its_argument() {
    for argument in [bad(), nan_set()] {
        for (wrap, expected) in [(false, "ok 0"), (true, "ok [[[0]]]")] {
            let calls = Cell::new(0);
            let seen = Cell::new(true);
            let default = |value: &Value| {
                calls.set(calls.get() + 1);
                // Called again with the same object, never with the token.
                seen.set(seen.get() && value.type_name() == argument.type_name());
                if calls.get() >= 4 {
                    return Ok(Value::from(0));
                }
                Ok(if wrap {
                    Value::List(vec![pyjson::argument()])
                } else {
                    pyjson::argument()
                })
            };
            let options = DumpsOptions {
                check_circular: false,
                default: JsonDefault::Function(&default),
                ..DumpsOptions::default()
            };
            assert_eq!(outcome(pyjson::dumps(&argument, &options)), expected);
            assert_eq!(calls.get(), 4);
            assert!(seen.get());
        }
    }
}

#[test]
fn the_argument_as_a_key_is_the_object() {
    for (argument, class) in [(bad(), "ValueError"), (nan_set(), "frozenset")] {
        let keyed = |_: &Value| Ok(dict(vec![(pyjson::argument(), Value::from(1))]));
        let mut options = DumpsOptions {
            default: JsonDefault::Function(&keyed),
            ..DumpsOptions::default()
        };
        assert_eq!(
            outcome(pyjson::dumps(&argument, &options)),
            format!("TypeError: keys must be str, int, float, bool or None, not {class}")
        );
        options.skipkeys = true;
        assert_eq!(outcome(pyjson::dumps(&argument, &options)), "ok {}");

        // Sorted, the keys compare with the object, also inside a tuple.
        let sorted = |_: &Value| {
            Ok(dict(vec![
                (pyjson::argument(), Value::from(1)),
                (Value::from(2), Value::from(2)),
            ]))
        };
        let in_tuple = |_: &Value| {
            Ok(dict(vec![
                (
                    Value::Tuple(vec![pyjson::argument(), Value::from(1)]),
                    Value::from(1),
                ),
                (Value::Tuple(vec![Value::from(2)]), Value::from(2)),
            ]))
        };
        for default in [
            JsonDefault::Function(&sorted),
            JsonDefault::Function(&in_tuple),
        ] {
            let options = DumpsOptions {
                skipkeys: true,
                sort_keys: true,
                default,
                ..DumpsOptions::default()
            };
            assert_eq!(
                outcome(pyjson::dumps(&argument, &options)),
                format!("TypeError: '<' not supported between instances of 'int' and '{class}'")
            );
        }
    }
}

#[test]
fn function_keys_compare_as_python_objects() {
    let function = || pydantic::function(|_, _, _, _| Ok(()));
    let options = DumpsOptions {
        skipkeys: true,
        sort_keys: true,
        ..DumpsOptions::default()
    };
    for (pairs, expected) in [
        (
            vec![(function(), 0), (Value::from(1), 2)],
            "'int' and 'function'",
        ),
        (
            vec![(Value::from(1), 2), (function(), 0)],
            "'function' and 'int'",
        ),
        (
            vec![(function(), 0), (function(), 2)],
            "'function' and 'function'",
        ),
    ] {
        let value = dict(
            pairs
                .into_iter()
                .map(|(key, value)| (key, Value::from(value)))
                .collect(),
        );
        assert_eq!(
            outcome(pyjson::dumps(&value, &options)),
            format!("TypeError: '<' not supported between instances of {expected}")
        );
    }
}

#[test]
fn a_single_key_is_not_compared() {
    let mut key = Value::from(0);
    for _ in 0..601 {
        key = Value::Tuple(vec![key]);
    }
    let value = dict(vec![(key, Value::from(0))]);
    let mut options = DumpsOptions {
        sort_keys: true,
        ..DumpsOptions::default()
    };
    assert_eq!(
        outcome(pyjson::dumps(&value, &options)),
        "TypeError: keys must be str, int, float, bool or None, not tuple"
    );
    options.skipkeys = true;
    assert_eq!(outcome(pyjson::dumps(&value, &options)), "ok {}");
}

#[test]
fn with_a_token_an_equal_copy_is_another_object() {
    // `default` returns `[bytes(bytearray(obj)), obj]` first, then 0: Python calls it
    // again for the copy and finds the argument itself, after two calls. (Without the
    // token, the port takes the equal copy for the argument: `rust/PORTING.md`.)
    let calls = Cell::new(0);
    let default = |value: &Value| {
        calls.set(calls.get() + 1);
        Ok(if calls.get() == 1 {
            Value::List(vec![value.clone(), pyjson::argument()])
        } else {
            Value::from(0)
        })
    };
    let options = DumpsOptions {
        default: JsonDefault::Function(&default),
        ..DumpsOptions::default()
    };
    assert_eq!(
        outcome(pyjson::dumps(&Value::Bytes(b"x".to_vec()), &options)),
        "ValueError: Circular reference detected"
    );
    assert_eq!(calls.get(), 2);
}
