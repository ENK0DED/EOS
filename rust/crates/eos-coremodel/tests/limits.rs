//! The limits of the port where the reference runs until the memory or the C stack is
//! exhausted: no golden case can record them, so these tests prove the typed errors. None
//! allocates by the size it checks.

mod common;

use common::build;
use eos_coremodel::pydantic::{self as core, LIST_EXTENSION_LIMIT, PrivateStore};
use eos_coremodel::pyjson::{self, DumpsOptions, INDENT_LIMIT, Indent, JsonDefault};
use eos_parity::Value as Golden;
use eos_pydantic::value::{Int, Value};

#[test]
fn an_indent_wider_than_the_limit_is_a_memory_error() {
    // The bound as a number, not taken from the constant under test.
    assert_eq!(INDENT_LIMIT, 16_777_216);
    let value = Value::List(vec![Value::from(1)]);
    let too_wide = 16_777_217;
    let error = pyjson::dumps(
        &value,
        &options(Some(Indent::Width(too_wide)), JsonDefault::Str),
    )
    .expect_err("refused before the allocation");
    assert_eq!(error.class, "MemoryError");
    assert_eq!(
        pyjson::dumps(
            &value,
            &options(Some(Indent::Width(i64::MAX)), JsonDefault::Str)
        )
        .expect_err("refused")
        .class,
        "MemoryError"
    );
    assert_eq!(
        pyjson::dumps(&value, &options(Some(Indent::Width(2)), JsonDefault::Str)).as_deref(),
        Ok("[\n  1\n]")
    );
    // A wide indent below the bound is written.
    let wide = pyjson::dumps(
        &value,
        &options(Some(Indent::Width(1000)), JsonDefault::Str),
    )
    .expect("below the bound");
    assert_eq!(wide, format!("[\n{}1\n]", " ".repeat(1000)));
}

#[test]
fn a_list_extended_beyond_the_limit_is_a_memory_error() {
    let mut instance = build("Settings", &Golden::map([("name", Golden::from("n"))]));
    let mut store = PrivateStore::new();
    // The bound as a number, not taken from the constant under test; the bound in
    // between (appending from a list that is not empty) is tested in `pydantic.rs`.
    assert_eq!(LIST_EXTENSION_LIMIT, 1_048_576);
    let path = "numbers/1048576";
    let error = core::set_nested_value(&mut instance, &mut store, path, &Value::from(1))
        .expect_err("refused before the allocation");
    assert_eq!(error.class, "MemoryError");
    let huge = format!("numbers/{}", "9".repeat(30));
    let error = core::set_nested_value(&mut instance, &mut store, &huge, &Value::from(1))
        .expect_err("refused");
    assert_eq!(error.class, "MemoryError");
    // Below the limit the list grows: index 3 of an empty list appends four items.
    core::set_nested_value(&mut instance, &mut store, "numbers/3", &Value::from(7))
        .expect("a short extension");
    let item = core::get_nested_value(&instance, "numbers/3").expect("the item");
    assert!(matches!(item, Value::Int(Int::Small(7))));
}

#[test]
fn loads_deeper_than_the_limit_is_a_recursion_error() {
    // The error names the kind of the container that is one too many, as Python's does.
    let arrays = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let objects = |depth: usize| format!("{}0{}", "{\"a\":".repeat(depth), "}".repeat(depth));
    let message = |kind: &str| {
        format!(
            "maximum recursion depth exceeded while decoding a JSON {kind} from a unicode string"
        )
    };
    for (text, kind) in [(arrays(501), "array"), (objects(501), "object")] {
        let error = pyjson::loads(&text).expect_err("too deep");
        assert_eq!(error.class, "RecursionError");
        assert_eq!(error.message, message(kind));
    }
    // An array below 500 objects is the one too many.
    let mixed = format!("{}[]{}", "{\"a\":".repeat(500), "}".repeat(500));
    assert_eq!(
        pyjson::loads(&mixed).expect_err("too deep").message,
        message("array")
    );
    assert!(pyjson::loads(&arrays(500)).is_ok());
    assert!(pyjson::loads(&objects(500)).is_ok());
}

/// The options of `json.dumps(indent=indent, default=default)`.
fn options(indent: Option<Indent>, default: JsonDefault<'_>) -> DumpsOptions<'_> {
    DumpsOptions {
        indent,
        default,
        ..DumpsOptions::default()
    }
}
