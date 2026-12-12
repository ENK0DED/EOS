//! Values nested as deep as `json.loads` nests them, on a thread with a 2 MiB stack.
//!
//! CPython 3.13 loads, compares and prints a `list` nested 9,000 levels deep; the crate builds,
//! clones, compares, prints and drops one on a 2 MiB stack (see `eos_pydantic::stack`).

use eos_pydantic::value::{Dict, Value, py_eq};

/// A depth `json.loads` of CPython 3.13 accepts.
const LEVELS: usize = 9_000;

/// Returns `[[...[1]...]]` with `levels` lists, a dict or a tuple every third level.
fn nested(levels: usize) -> Value {
    let mut value = Value::from(1);
    for level in 0..levels {
        value = match level % 3 {
            0 => Value::List(vec![value]),
            1 => Value::Tuple(vec![value]),
            _ => Value::Dict(Dict::from_str_pairs(vec![("k".to_owned(), value)])),
        };
    }
    value
}

/// Runs `f` on a new thread with a 2 MiB stack and returns its result.
fn on_small_stack<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("no stack overflow")
}

#[test]
fn a_deep_value_drops() {
    on_small_stack(|| drop(nested(LEVELS)));
}

#[test]
fn a_deep_value_clones() {
    assert!(on_small_stack(|| {
        let value = nested(LEVELS);
        let copy = value.clone();
        py_eq(&value, &copy)
    }));
}

#[test]
fn deep_values_compare() {
    let (same, different) = on_small_stack(|| {
        let value = nested(LEVELS);
        let other = nested(LEVELS);
        let shorter = nested(LEVELS - 1);
        (py_eq(&value, &other), py_eq(&value, &shorter))
    });
    assert!(same);
    assert!(!different);
}

#[test]
fn a_deep_value_has_a_repr() {
    let length = on_small_stack(|| nested(LEVELS).repr().len());
    // "[" and "]" per list level, "(" and ",)" per tuple level, "{'k': " and "}" per dict
    // level, and "1".
    assert_eq!(length, 3_000 * 2 + 3_000 * 3 + 3_000 * 7 + 1);
}
