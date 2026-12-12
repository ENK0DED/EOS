//! Values as deep as the port takes them, and deeper: every helper returns a result or a
//! `RecursionError`, and nothing ends the process. Each test runs its body on a thread
//! with a 2 MiB stack in a child process (this test binary started again for the one
//! test), so that a stack overflow fails the test instead of aborting the binary.

use std::process::{Command, Stdio};
use std::sync::Arc;

use eos_coremodel::pydantic::{self as core, DEPTH_LIMIT, DumpArgs, PrivateStore};
use eos_coremodel::pyjson::{self, DumpsOptions, Indent, JsonDefault};
use eos_pydantic::model;
use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{Dict, Int, Value};

/// The variable that tells a child process which test body to run.
const CHILD: &str = "EOS_COREMODEL_DEEP_CHILD";

/// The stack of the thread a body runs on: that of a thread Rust spawns by default.
const STACK: usize = 2 << 20;

/// Runs `body` on a thread with a [`STACK`] stack in a child process.
fn in_child(name: &str, body: fn()) {
    if std::env::var(CHILD).as_deref() == Ok(name) {
        let thread = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(body)
            .expect("a thread");
        thread.join().expect("the body passed");
        return;
    }
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", name, "--test-threads=1", "--nocapture"])
        .env(CHILD, name)
        .stdin(Stdio::null())
        .output()
        .expect("the child process ran");
    assert!(
        output.status.success(),
        "{name} ended with {}:\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// `depth` nested lists around `0`.
fn lists(depth: usize) -> Value {
    let mut value = Value::from(0);
    for _ in 0..depth {
        value = Value::List(vec![value]);
    }
    value
}

/// `depth` nested dicts `{"a": ...}` around `0`.
fn dicts(depth: usize) -> Value {
    let mut value = Value::from(0);
    for _ in 0..depth {
        value = Value::Dict(Dict::from_str_pairs(vec![("a".to_owned(), value)]));
    }
    value
}

/// Drops a value of any depth without recursion.
fn dismantle(value: Value) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items) | Value::Tuple(items) | Value::Set(items) => stack.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    stack.push(key);
                    stack.push(item);
                }
            }
            Value::Model(model) => {
                let model = *model;
                stack.extend(model.dict.into_iter().map(|(_, item)| item));
            }
            _ => {}
        }
    }
}

/// `class D(PydanticBaseModel): payload: Any = None; flag: int = 0;
/// grid: list[list[list[int]]] = [[[]]]`.
fn class_d() -> Arc<ModelClass> {
    core::pydantic_base_model("D")
        .field("payload", Type::Any, Field::default(Value::None))
        .field("flag", Type::Int, Field::default(0))
        .field(
            "grid",
            Type::list(Type::list(Type::list(Type::Int))),
            Field::default(Value::List(vec![Value::List(vec![
                Value::List(Vec::new()),
            ])])),
        )
        .build()
}

/// `D.model_construct(payload=payload)`.
fn d_with(payload: Value) -> Value {
    model::model_construct(&class_d(), vec![("payload".to_owned(), payload)])
}

fn is_int(value: &Value, expected: i64) -> bool {
    matches!(value, Value::Int(Int::Small(found)) if *found == expected)
}

fn recursion_error<T: std::fmt::Debug>(result: Result<T, eos_coremodel::error::PyError>) {
    let error = result.expect_err("too deep");
    assert_eq!(error.class, "RecursionError", "{error}");
    assert_eq!(error.message, "maximum recursion depth exceeded");
}

/// The text of `depth` nested arrays around `0` and of `depth` nested objects.
fn texts(depth: usize) -> (String, String) {
    (
        format!("{}0{}", "[".repeat(depth), "]".repeat(depth)),
        format!("{}0{}", "{\"a\":".repeat(depth), "}".repeat(depth)),
    )
}

#[test]
fn the_deepest_text_loads_passes_every_helper() {
    in_child("the_deepest_text_loads_passes_every_helper", || {
        let depth = pyjson::LOADS_DEPTH_LIMIT;
        let (array, object) = texts(depth);
        assert_eq!(depth, 500);
        let payload = pyjson::loads(&array).expect("the deepest array");
        let nested = pyjson::loads(&object).expect("the deepest object");

        // get: one element at the end of the path, and the whole field.
        let mut instance = d_with(payload);
        let path = format!("payload{}", "/0".repeat(depth));
        let found = core::get_nested_value(&instance, &path).expect("the innermost item");
        assert!(is_int(&found, 0));
        let field = core::get_nested_value(&instance, "payload").expect("the field");

        // track an unrelated field, set it, replace the deep field and set it again.
        let mut store = PrivateStore::new();
        let callback = core::function(|_, _, _, _| Ok(()));
        core::track_nested_value(&instance, &mut store, "flag", &callback).expect("tracked");
        core::track_nested_value(&instance, &mut store, "payload", &callback).expect("tracked");
        core::set_nested_value(&mut instance, &mut store, "flag", &Value::from(1)).expect("set");
        core::set_nested_value(&mut instance, &mut store, "payload", &Value::None).expect("set");
        core::set_nested_value(&mut instance, &mut store, "payload", &field).expect("set");
        core::set_nested_value(&mut instance, &mut store, "grid/0/0", &field).expect("set");

        // merge and dump.
        let merged = core::deep_merge(&nested, &nested).expect("merged");
        let update = Value::Dict(Dict::from_str_pairs(vec![("payload".to_owned(), nested)]));
        let merged_model = core::merge_models(&instance, &update).expect("merged");
        core::model_dump(&instance, &DumpArgs::default()).expect("dumped");
        let json_mode = DumpArgs {
            json_mode: true,
            ..DumpArgs::default()
        };
        let _ = core::model_dump(&instance, &json_mode);
        // The text of the instance is one level deeper than its payload: loads refuses it.
        let text = core::to_json(&instance).expect("written");
        match core::from_json(&class_d(), &text) {
            Err(core::FromJsonError::Json(error)) => assert_eq!(error.class, "RecursionError"),
            other => panic!("not refused: {other:?}"),
        }
        let (_, inner_object) = texts(depth - 1);
        let text = format!("{{\"payload\": {inner_object}}}");
        core::from_json(&class_d(), &text).expect("read");
        core::reset_to_defaults(&mut instance).expect("reset");

        // drop: every value here goes out of scope on this thread.
        drop((merged, merged_model, field, instance, store));
    });
}

#[test]
fn deeper_values_raise_recursion_error() {
    in_child("deeper_values_raise_recursion_error", || {
        // Text one level deeper than the bound.
        let (array, object) = texts(pyjson::LOADS_DEPTH_LIMIT + 1);
        assert_eq!(
            pyjson::loads(&array).expect_err("too deep").class,
            "RecursionError"
        );
        assert_eq!(
            pyjson::loads(&object).expect_err("too deep").class,
            "RecursionError"
        );

        // Values made in Rust, far deeper than any helper takes.
        let deep = 20_000;
        let deep_dicts = dicts(deep);
        recursion_error(core::deep_merge(&deep_dicts, &Value::Dict(Dict::new())));
        recursion_error(core::deep_merge(&Value::Dict(Dict::new()), &deep_dicts));
        let mut instance = d_with(lists(deep));
        recursion_error(core::get_nested_value(&instance, "payload"));
        assert!(is_int(
            &core::get_nested_value(&instance, "flag").expect("the flag"),
            0
        ));
        let path = format!("payload{}", "/0".repeat(deep));
        assert!(is_int(
            &core::get_nested_value(&instance, &path).expect("the innermost item"),
            0
        ));
        let mut store = PrivateStore::new();
        recursion_error(core::set_nested_value(
            &mut instance,
            &mut store,
            "flag",
            &Value::from(1),
        ));
        recursion_error(core::model_dump(&instance, &DumpArgs::default()));
        recursion_error(core::merge_models(&instance, &Value::Dict(Dict::new())));
        recursion_error(core::to_json(&instance));
        recursion_error(core::reset_to_defaults(&mut instance));
        // The store keeps a copy of the instance that registers.
        let callback = core::function(|_, _, _, _| Ok(()));
        recursion_error(core::track_nested_value(
            &instance, &mut store, "flag", &callback,
        ));
        let data = Value::Dict(Dict::from_str_pairs(vec![(
            "payload".to_owned(),
            lists(deep),
        )]));
        let error = core::from_dict(&class_d(), &data).expect_err("too deep");
        assert!(format!("{error:?}").contains("RecursionError"), "{error:?}");
        dismantle(data);

        // A value that would be deeper than the bound at its place: below the model and
        // two lists, a value of 597 nested lists makes 600 levels.
        assert_eq!(DEPTH_LIMIT, 600);
        let mut shallow = d_with(lists(590));
        recursion_error(core::set_nested_value(
            &mut shallow,
            &mut store,
            "grid/0/0",
            &lists(598),
        ));
        recursion_error(core::set_nested_value(
            &mut shallow,
            &mut store,
            "payload",
            &lists(600),
        ));
        core::set_nested_value(&mut shallow, &mut store, "grid/0/0", &lists(597))
            .expect("in bounds");
        core::set_nested_value(&mut shallow, &mut store, "payload", &lists(599))
            .expect("in bounds");
        // get copies the value it finds, not the instance.
        recursion_error(core::get_nested_value(&d_with(lists(601)), "payload"));
        core::get_nested_value(&d_with(lists(600)), "payload").expect("in bounds");

        dismantle(instance);
        dismantle(deep_dicts);
        dismantle(shallow);
    });
}

/// The `RecursionError` the encoder raises when it opens one container too many.
fn encoding_error(result: Result<String, eos_coremodel::error::PyError>) {
    let error = result.expect_err("too deep");
    assert_eq!(error.class, "RecursionError", "{error}");
    assert_eq!(
        error.message,
        "maximum recursion depth exceeded while encoding a JSON object"
    );
}

#[test]
fn dumps_counts_the_open_containers_as_python_does() {
    in_child("dumps_counts_the_open_containers_as_python_does", || {
        // At the top level of a script CPython 3.13 writes 9,998 nested containers and
        // refuses the 9,999th; an empty innermost container counts.
        for deep in [lists(9_998), dicts(9_998)] {
            let text = pyjson::dumps(&deep, &options(None, JsonDefault::Str)).expect("in bounds");
            assert_eq!(
                text.len(),
                9_998 * if text.starts_with('[') { 2 } else { 7 } + 1
            );
            dismantle(deep);
        }
        let mut empty = Value::List(Vec::new());
        for _ in 0..9_997 {
            empty = Value::List(vec![empty]);
        }
        pyjson::dumps(&empty, &options(Some(Indent::Width(0)), JsonDefault::Str))
            .expect("in bounds");
        let deeper = Value::List(vec![empty]);
        encoding_error(pyjson::dumps(
            &deeper,
            &options(Some(Indent::Width(0)), JsonDefault::Str),
        ));
        dismantle(deeper);
        for deeper in [lists(9_999), dicts(9_999), lists(20_000)] {
            encoding_error(pyjson::dumps(&deeper, &options(None, JsonDefault::Str)));
            dismantle(deeper);
        }

        // A Python function as `default` holds two more while it runs, and the value it
        // returns one while it is written: below 9,996 lists `default` returning `[1]`
        // runs, below 9,997 its call fails.
        let wrap = |_: &Value| Ok(Value::List(vec![Value::from(1)]));
        let around = |depth: usize| {
            let mut value = Value::Bytes(b"x".to_vec());
            for _ in 0..depth {
                value = Value::List(vec![value]);
            }
            value
        };
        let fits = around(9_996);
        let text =
            pyjson::dumps(&fits, &options(None, JsonDefault::Function(&wrap))).expect("in bounds");
        assert!(text.contains("[[1]]"));
        dismantle(fits);
        let deeper = around(9_997);
        recursion_error(pyjson::dumps(
            &deeper,
            &options(None, JsonDefault::Function(&wrap)),
        ));
        dismantle(deeper);
    });
}

#[test]
fn dumps_counts_the_calls_of_default_as_python_does() {
    in_child("dumps_counts_the_calls_of_default_as_python_does", || {
        let around = |depth: usize| {
            let mut value = Value::Bytes(b"x".to_vec());
            for _ in 0..depth {
                value = Value::List(vec![value]);
            }
            value
        };
        // `default=str` holds one more for `str`: it runs below 9,997 lists, not 9,998.
        let fits = around(9_997);
        let text = pyjson::dumps(&fits, &options(None, JsonDefault::Str)).expect("in bounds");
        assert!(text.contains("\"b'x'\""));
        dismantle(fits);
        let deeper = around(9_998);
        let error = pyjson::dumps(&deeper, &options(None, JsonDefault::Str)).expect_err("deep");
        assert_eq!(error.class, "RecursionError");
        assert_eq!(
            error.message,
            "maximum recursion depth exceeded while getting the str of an object"
        );
        dismantle(deeper);

        // Without `default`, `JSONEncoder.default` (a Python method) holds two more.
        let fits = around(9_996);
        let error = pyjson::dumps(&fits, &options(None, JsonDefault::Raise)).expect_err("bytes");
        assert_eq!(
            error.message,
            "Object of type bytes is not JSON serializable"
        );
        dismantle(fits);
        let deeper = around(9_997);
        recursion_error(pyjson::dumps(&deeper, &options(None, JsonDefault::Raise)));
        dismantle(deeper);

        // A `default` returning its argument without `check_circular`: each value it
        // returns holds one, so Python makes 9,997 calls and fails at the 9,998th.
        let calls = std::cell::Cell::new(0_usize);
        let identity = |value: &Value| {
            calls.set(calls.get() + 1);
            Ok(value.clone())
        };
        let unchecked = DumpsOptions {
            check_circular: false,
            default: JsonDefault::Function(&identity),
            ..DumpsOptions::default()
        };
        recursion_error(pyjson::dumps(&Value::Bytes(b"x".to_vec()), &unchecked));
        assert_eq!(calls.get(), 9_997);
        // With it, the second call finds its argument still open.
        calls.set(0);
        let checked = options(None, JsonDefault::Function(&identity));
        let error = pyjson::dumps(&Value::Bytes(b"x".to_vec()), &checked).expect_err("circular");
        assert_eq!(error.class, "ValueError");
        assert_eq!(error.message, "Circular reference detected");
        assert_eq!(calls.get(), 1);
    });
}

/// The options of `json.dumps(indent=indent, default=default)`.
fn options(indent: Option<Indent>, default: JsonDefault<'_>) -> DumpsOptions<'_> {
    DumpsOptions {
        indent,
        default,
        ..DumpsOptions::default()
    }
}

/// The depth of the values the tests below give the crate to own: far beyond what
/// `eos-pydantic` drops by recursion on a 2 MiB stack.
const OWNED: usize = 50_000;

#[test]
fn the_encoder_lets_go_of_deep_values_a_default_returned() {
    in_child(
        "the_encoder_lets_go_of_deep_values_a_default_returned",
        || {
            let bytes = Value::Bytes(vec![0, 255]);
            // An item fails before the deep one is written (Python: the ValueError of NaN).
            let failing = |_: &Value| Ok(Value::List(vec![Value::Float(f64::NAN), lists(OWNED)]));
            let strict = DumpsOptions {
                allow_nan: false,
                default: JsonDefault::Function(&failing),
                ..DumpsOptions::default()
            };
            let error = pyjson::dumps(&bytes, &strict).expect_err("NaN");
            assert_eq!(
                error.message,
                "Out of range float values are not JSON compliant: nan"
            );
            // The value is deeper than the encoder goes.
            let deep = |_: &Value| Ok(lists(OWNED));
            encoding_error(pyjson::dumps(
                &bytes,
                &options(None, JsonDefault::Function(&deep)),
            ));
            // The deep value is that of a skipped key.
            let skipped = |_: &Value| {
                let mut dict = Dict::new();
                dict.insert(Value::Tuple(vec![Value::from(1)]), lists(OWNED));
                dict.insert(Value::from("a"), Value::from(1));
                Ok(Value::Dict(dict))
            };
            let skipping = DumpsOptions {
                skipkeys: true,
                default: JsonDefault::Function(&skipped),
                ..DumpsOptions::default()
            };
            assert_eq!(
                pyjson::dumps(&bytes, &skipping).expect("skipped"),
                "{\"a\": 1}"
            );
            // A deep value holding an object for `default`, which is then called with an
            // object of the value it returned; the function refuses it.
            let calls = std::cell::Cell::new(0);
            let nested = |_: &Value| {
                calls.set(calls.get() + 1);
                if calls.get() > 1 {
                    return Err(eos_coremodel::error::PyError::new("LookupError", "twice"));
                }
                let mut value = Value::Bytes(b"x".to_vec());
                for _ in 0..OWNED {
                    value = Value::Tuple(vec![value]);
                }
                Ok(Value::List(vec![Value::Bytes(b"y".to_vec()), value]))
            };
            let error = pyjson::dumps(&bytes, &options(None, JsonDefault::Function(&nested)))
                .expect_err("refused");
            assert_eq!(error.class, "LookupError");
        },
    );
}

#[test]
fn the_private_store_lets_go_of_deep_attributes() {
    in_child("the_private_store_lets_go_of_deep_attributes", || {
        let instance = d_with(Value::None);
        let mut store = PrivateStore::new();
        store.set(&instance, "deep", lists(OWNED)).expect("set");
        // A copy of the attribute is as deep: refused as every copy beyond the bound.
        recursion_error(store.get(&instance, "deep", Value::None));
        // Replaced, deleted, a default not used, the store dropped.
        store
            .set(&instance, "deep", lists(OWNED))
            .expect("replaced");
        store.del(&instance, "deep").expect("deleted");
        assert!(matches!(
            store.get(&instance, "deep", Value::None).expect("gone"),
            Value::None
        ));
        store.set(&instance, "flag", Value::from(1)).expect("set");
        let found = store.get(&instance, "flag", lists(OWNED)).expect("found");
        assert!(is_int(&found, 1));
        let default = store
            .get(&instance, "other", lists(OWNED))
            .expect("the default");
        dismantle(default);
        store.set(&instance, "deep", lists(OWNED)).expect("set");
        store.forget(&instance);
        store.set(&instance, "deep", lists(OWNED)).expect("set");
        drop(store);
    });
}

/// `class T(PydanticBaseModel): flag: int = 0` with the computed fields `tree`, `OWNED`
/// nested lists around `0`, and `forest`, `{"a": tree, "b": [tree, 0]}`.
fn class_t() -> Arc<ModelClass> {
    core::pydantic_base_model("T")
        .field("flag", Type::Int, Field::default(0))
        .computed_field("tree", Type::Any, None, |_| lists(OWNED))
        .computed_field("forest", Type::Any, None, |_| {
            Value::Dict(Dict::from_str_pairs(vec![
                ("a".to_owned(), lists(OWNED)),
                (
                    "b".to_owned(),
                    Value::List(vec![lists(OWNED), Value::from(0)]),
                ),
            ]))
        })
        .build()
}

#[test]
fn deep_values_of_computed_fields_are_read_without_copies() {
    in_child(
        "deep_values_of_computed_fields_are_read_without_copies",
        || {
            let mut instance = model::model_construct(&class_t(), Vec::new());
            // Python: 0.
            let path = format!("tree{}", "/0".repeat(OWNED));
            let found = core::get_nested_value(&instance, &path).expect("the innermost item");
            assert!(is_int(&found, 0));
            // Each step leaves deep values beside the one it goes to.
            let found = core::get_nested_value(&instance, "forest/b/1").expect("the int");
            assert!(is_int(&found, 0));
            // The value itself, and a part of it, as Python returns them.
            dismantle(core::get_nested_value(&instance, "tree").expect("the tree"));
            dismantle(core::get_nested_value(&instance, "tree/0/0").expect("a part"));
            // set reads the old value before it refuses the computed field, with and without
            // callbacks.
            let mut store = PrivateStore::new();
            let refused = |result: eos_coremodel::error::PyResult<()>| {
                let error = result.expect_err("read-only");
                assert_eq!(error.class, "TypeError", "{error}");
            };
            refused(core::set_nested_value(
                &mut instance,
                &mut store,
                "tree",
                &Value::from(3),
            ));
            let callback = core::function(|_, _, _, _| Ok(()));
            core::track_nested_value(&instance, &mut store, "flag", &callback).expect("tracked");
            refused(core::set_nested_value(
                &mut instance,
                &mut store,
                "tree",
                &Value::from(3),
            ));
        },
    );
}
