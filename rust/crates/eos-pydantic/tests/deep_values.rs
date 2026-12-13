//! Values nested as deep as `json.loads` nests them, on a thread with a 2 MiB stack.
//!
//! CPython 3.13 loads, compares and prints a `list` nested 9,000 levels deep; the crate builds,
//! clones, compares, prints and drops one on a 2 MiB stack (see `eos_pydantic::stack`), and
//! writes the `Debug` text of one 30,000 levels deep.

use eos_pydantic::value::{Dict, Value, py_eq};

/// A depth `json.loads` of CPython 3.13 accepts.
const LEVELS: usize = 9_000;

/// Returns `[[...[1]...]]` with `levels` lists, a dict or a tuple every third level.
fn nested(levels: usize) -> Value {
    nested_around(levels, Value::from(1))
}

/// Returns `leaf` inside `levels` lists, a dict or a tuple every third level.
fn nested_around(levels: usize, leaf: Value) -> Value {
    let mut value = leaf;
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
    let (same, different, different_leaf) = on_small_stack(|| {
        let value = nested(LEVELS);
        let other = nested(LEVELS);
        let shorter = nested(LEVELS - 1);
        let other_leaf = nested_around(LEVELS, Value::from(2));
        (
            py_eq(&value, &other),
            py_eq(&value, &shorter),
            py_eq(&value, &other_leaf),
        )
    });
    assert!(same);
    assert!(!different);
    assert!(
        !different_leaf,
        "trees of the same depth that differ at the leaf"
    );
}

#[test]
fn a_deep_value_has_a_repr() {
    let length = on_small_stack(|| nested(LEVELS).repr().len());
    // "[" and "]" per list level, "(" and ",)" per tuple level, "{'k': " and "}" per dict
    // level, and "1".
    assert_eq!(length, 3_000 * 2 + 3_000 * 3 + 3_000 * 7 + 1);
}

/// A depth past Python's: `Debug` has no Python counterpart, and a value this deep still
/// drops on a 2 MiB stack.
const DEBUG_LEVELS: usize = 30_000;

#[test]
fn a_deep_value_has_a_debug_text() {
    let length = on_small_stack(|| format!("{:?}", nested(DEBUG_LEVELS)).len());
    // "List([" and "])" per list level, "Tuple([" and "])" per tuple level,
    // `Dict(Dict([(Str("k"), ` and ")]))" per dict level, and "Int(Small(1))".
    assert_eq!(length, 10_000 * 8 + 10_000 * 9 + 10_000 * 26 + 13);
}

#[test]
fn the_debug_text_names_each_variant() {
    let value = Value::List(vec![
        Value::from(1),
        Value::Tuple(vec![Value::Float(0.5), Value::None]),
        Value::Dict(Dict::from_str_pairs(vec![(
            "k".to_owned(),
            Value::from("v"),
        )])),
        Value::Set(vec![Value::Bool(true)]),
        Value::FrozenSet(vec![]),
        Value::Bytes(vec![1]),
    ]);
    assert_eq!(
        format!("{value:?}"),
        "List([Int(Small(1)), Tuple([Float(0.5), None]), \
         Dict(Dict([(Str(\"k\"), Str(\"v\"))])), Set([Bool(true)]), FrozenSet([]), Bytes([1])])"
    );
}
