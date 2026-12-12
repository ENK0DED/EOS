//! The limits of the port where the reference runs until the memory or the C stack is
//! exhausted: no golden case can record them, so these tests prove the typed errors. None
//! allocates by the size it checks.

mod common;

use common::build;
use eos_coremodel::pydantic::{self as core, LIST_EXTENSION_LIMIT, PrivateStore};
use eos_coremodel::pyjson::{self, DUMPS_DEPTH_LIMIT, INDENT_LIMIT, LOADS_DEPTH_LIMIT};
use eos_parity::Value as Golden;
use eos_pydantic::value::{Int, Value};

#[test]
fn an_indent_wider_than_the_limit_is_a_memory_error() {
    let value = Value::List(vec![Value::from(1)]);
    let too_wide = i64::try_from(INDENT_LIMIT + 1).expect("a small limit");
    let error = pyjson::dumps(&value, Some(too_wide), &pyjson::default_str)
        .expect_err("refused before the allocation");
    assert_eq!(error.class, "MemoryError");
    assert_eq!(
        pyjson::dumps(&value, Some(i64::MAX), &pyjson::default_str)
            .expect_err("refused")
            .class,
        "MemoryError"
    );
    assert_eq!(
        pyjson::dumps(&value, Some(2), &pyjson::default_str).as_deref(),
        Ok("[\n  1\n]")
    );
}

#[test]
fn a_list_extended_beyond_the_limit_is_a_memory_error() {
    let mut instance = build("Settings", &Golden::map([("name", Golden::from("n"))]));
    let mut store = PrivateStore::new();
    let path = format!("numbers/{LIST_EXTENSION_LIMIT}");
    let error = core::set_nested_value(&mut instance, &mut store, &path, &Value::from(1))
        .expect_err("refused before the allocation");
    assert_eq!(error.class, "MemoryError");
    let huge = format!("numbers/{}", "9".repeat(30));
    let error =
        core::set_nested_value(&mut instance, &mut store, &huge, &Value::from(1)).expect_err("refused");
    assert_eq!(error.class, "MemoryError");
    // Below the limit the list grows: index 3 of an empty list appends four items.
    core::set_nested_value(&mut instance, &mut store, "numbers/3", &Value::from(7))
        .expect("a short extension");
    let item = core::get_nested_value(&instance, "numbers/3").expect("the item");
    assert!(matches!(item, Value::Int(Int::Small(7))));
}

#[test]
fn loads_deeper_than_the_limit_is_a_recursion_error() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let error = pyjson::loads(&nested(LOADS_DEPTH_LIMIT + 1)).expect_err("too deep");
    assert_eq!(error.class, "RecursionError");
    assert_eq!(
        error.message,
        "maximum recursion depth exceeded while decoding a JSON object from a unicode string"
    );
    assert!(pyjson::loads(&nested(100)).is_ok());
}

#[test]
fn dumps_deeper_than_the_limit_is_a_recursion_error() {
    let mut value = Value::List(Vec::new());
    for _ in 0..=DUMPS_DEPTH_LIMIT {
        value = Value::List(vec![value]);
    }
    let error = pyjson::dumps(&value, None, &pyjson::default_str).expect_err("too deep");
    assert_eq!(error.class, "RecursionError");
    assert_eq!(
        error.message,
        "maximum recursion depth exceeded while encoding a JSON object"
    );
}
