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
        .expect("D has no root")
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
        // The same at a dict: below the model and the dict, 598 lists make 600 levels, and
        // one dict deeper 597.
        let class_k = core::pydantic_base_model("K")
            .field(
                "table",
                Type::dict(Type::Str, Type::list(Type::Int)),
                Field::default(Value::Dict(Dict::new())),
            )
            .field(
                "tables",
                Type::dict(Type::Str, Type::dict(Type::Str, Type::list(Type::Int))),
                Field::default(Value::Dict(Dict::new())),
            )
            .build();
        let mut keyed = model::model_construct(
            &class_k,
            vec![(
                "tables".to_owned(),
                Value::Dict(Dict::from_str_pairs(vec![(
                    "inner".to_owned(),
                    Value::Dict(Dict::new()),
                )])),
            )],
        )
        .expect("K has no root");
        recursion_error(core::set_nested_value(
            &mut keyed,
            &mut store,
            "table/k",
            &lists(599),
        ));
        core::set_nested_value(&mut keyed, &mut store, "table/k", &lists(598)).expect("in bounds");
        recursion_error(core::set_nested_value(
            &mut keyed,
            &mut store,
            "tables/inner/k",
            &lists(598),
        ));
        core::set_nested_value(&mut keyed, &mut store, "tables/inner/k", &lists(597))
            .expect("in bounds");
        // A value too deep for its place is refused before the walk changes anything:
        // `grid` stays empty (Python appends the two lists and assigns).
        let mut empty_grid = model::model_construct(
            &class_d(),
            vec![("grid".to_owned(), Value::List(Vec::new()))],
        )
        .expect("D has no root");
        recursion_error(core::set_nested_value(
            &mut empty_grid,
            &mut store,
            "grid/0/0",
            &lists(598),
        ));
        let grid = core::get_nested_value(&empty_grid, "grid").expect("the grid");
        assert!(
            matches!(&grid, Value::List(items) if items.is_empty()),
            "{grid:?}"
        );
        core::set_nested_value(&mut empty_grid, &mut store, "grid/0/0", &lists(597))
            .expect("in bounds");
        dismantle(keyed);
        dismantle(empty_grid);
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

        // Without `default`, `JSONEncoder.default` (a Python method) holds two more, and
        // the `TypeError` it builds one more: below 9,995 lists it raises the `TypeError`,
        // below 9,996 building it fails, below 9,997 the call.
        let fits = around(9_995);
        let error = pyjson::dumps(&fits, &options(None, JsonDefault::Raise)).expect_err("bytes");
        assert_eq!(
            error.message,
            "Object of type bytes is not JSON serializable"
        );
        dismantle(fits);
        let building = around(9_996);
        let error = pyjson::dumps(&building, &options(None, JsonDefault::Raise)).expect_err("deep");
        assert_eq!(error.class, "RecursionError");
        assert_eq!(
            error.message,
            "maximum recursion depth exceeded while calling a Python object"
        );
        dismantle(building);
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

/// `json.dumps` of the value at the end of `n` nested lists, at the top level of a script
/// (CPython 3.13): the label of the case (see [`last_depth_case`]), `n`, and `ok <length
/// of the text>` or `<class>: <message>` as Python printed them. The script nests
/// `x = [x]` `n` times around the leaf and calls `json.dumps(x, **keywords)` for every `n`
/// from 9,993 to 9,999 (`rust/PORTING.md`, "The encoder at its last depths").
const LAST_DEPTHS: &[(&str, usize, &str)] = &[
    (
        "bytes raise",
        9_993,
        "TypeError: Object of type bytes is not JSON serializable",
    ),
    (
        "bytes raise",
        9_994,
        "TypeError: Object of type bytes is not JSON serializable",
    ),
    (
        "bytes raise",
        9_995,
        "TypeError: Object of type bytes is not JSON serializable",
    ),
    (
        "bytes raise",
        9_996,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "bytes raise",
        9_997,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "bytes raise",
        9_998,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "bytes raise",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("bytes str", 9_993, "ok 19992"),
    ("bytes str", 9_994, "ok 19994"),
    ("bytes str", 9_995, "ok 19996"),
    ("bytes str", 9_996, "ok 19998"),
    ("bytes str", 9_997, "ok 20000"),
    (
        "bytes str",
        9_998,
        "RecursionError: maximum recursion depth exceeded while getting the str of an object",
    ),
    (
        "bytes str",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("bytes fn", 9_993, "ok 19989"),
    ("bytes fn", 9_994, "ok 19991"),
    ("bytes fn", 9_995, "ok 19993"),
    ("bytes fn", 9_996, "ok 19995"),
    (
        "bytes fn",
        9_997,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "bytes fn",
        9_998,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "bytes fn",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("str keys sorted", 9_993, "ok 20002"),
    ("str keys sorted", 9_994, "ok 20004"),
    ("str keys sorted", 9_995, "ok 20006"),
    ("str keys sorted", 9_996, "ok 20008"),
    (
        "str keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "str keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "str keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("int keys sorted", 9_993, "ok 20002"),
    ("int keys sorted", 9_994, "ok 20004"),
    ("int keys sorted", 9_995, "ok 20006"),
    ("int keys sorted", 9_996, "ok 20008"),
    (
        "int keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "int keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "int keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("one key sorted", 9_993, "ok 19994"),
    ("one key sorted", 9_994, "ok 19996"),
    ("one key sorted", 9_995, "ok 19998"),
    ("one key sorted", 9_996, "ok 20000"),
    ("one key sorted", 9_997, "ok 20002"),
    (
        "one key sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "one key sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("str keys unsorted", 9_993, "ok 20002"),
    ("str keys unsorted", 9_994, "ok 20004"),
    ("str keys unsorted", 9_995, "ok 20006"),
    ("str keys unsorted", 9_996, "ok 20008"),
    ("str keys unsorted", 9_997, "ok 20010"),
    (
        "str keys unsorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "str keys unsorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "nan no allow",
        9_993,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan no allow",
        9_994,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan no allow",
        9_995,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan no allow",
        9_996,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan no allow",
        9_997,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan no allow",
        9_998,
        "RecursionError: maximum recursion depth exceeded while getting the repr of an object",
    ),
    (
        "nan no allow",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "nan key no allow",
        9_993,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan key no allow",
        9_994,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan key no allow",
        9_995,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan key no allow",
        9_996,
        "ValueError: Out of range float values are not JSON compliant: nan",
    ),
    (
        "nan key no allow",
        9_997,
        "RecursionError: maximum recursion depth exceeded while getting the repr of an object",
    ),
    (
        "nan key no allow",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "nan key no allow",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "inf key no allow sorted",
        9_993,
        "ValueError: Out of range float values are not JSON compliant: inf",
    ),
    (
        "inf key no allow sorted",
        9_994,
        "ValueError: Out of range float values are not JSON compliant: inf",
    ),
    (
        "inf key no allow sorted",
        9_995,
        "ValueError: Out of range float values are not JSON compliant: inf",
    ),
    (
        "inf key no allow sorted",
        9_996,
        "ValueError: Out of range float values are not JSON compliant: inf",
    ),
    (
        "inf key no allow sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "inf key no allow sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "inf key no allow sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("tuple keys sorted", 9_993, "ok 19988"),
    ("tuple keys sorted", 9_994, "ok 19990"),
    ("tuple keys sorted", 9_995, "ok 19992"),
    (
        "tuple keys sorted",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "tuple keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "tuple keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("nested tuple keys sorted", 9_993, "ok 19988"),
    ("nested tuple keys sorted", 9_994, "ok 19990"),
    (
        "nested tuple keys sorted",
        9_995,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "nested tuple keys sorted",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "nested tuple keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "nested tuple keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "nested tuple keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "mixed keys sorted",
        9_993,
        "TypeError: '<' not supported between instances of 'str' and 'int'",
    ),
    (
        "mixed keys sorted",
        9_994,
        "TypeError: '<' not supported between instances of 'str' and 'int'",
    ),
    (
        "mixed keys sorted",
        9_995,
        "TypeError: '<' not supported between instances of 'str' and 'int'",
    ),
    (
        "mixed keys sorted",
        9_996,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "mixed keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "mixed keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "mixed keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("nan", 9_993, "ok 19989"),
    ("nan", 9_994, "ok 19991"),
    ("nan", 9_995, "ok 19993"),
    ("nan", 9_996, "ok 19995"),
    ("nan", 9_997, "ok 19997"),
    ("nan", 9_998, "ok 19999"),
    (
        "nan",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("empty list", 9_993, "ok 19988"),
    ("empty list", 9_994, "ok 19990"),
    ("empty list", 9_995, "ok 19992"),
    ("empty list", 9_996, "ok 19994"),
    ("empty list", 9_997, "ok 19996"),
    (
        "empty list",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "empty list",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple key",
        9_993,
        "TypeError: keys must be str, int, float, bool or None, not tuple",
    ),
    (
        "tuple key",
        9_994,
        "TypeError: keys must be str, int, float, bool or None, not tuple",
    ),
    (
        "tuple key",
        9_995,
        "TypeError: keys must be str, int, float, bool or None, not tuple",
    ),
    (
        "tuple key",
        9_996,
        "TypeError: keys must be str, int, float, bool or None, not tuple",
    ),
    (
        "tuple key",
        9_997,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "tuple key",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple key",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("tuple key skip", 9_993, "ok 19988"),
    ("tuple key skip", 9_994, "ok 19990"),
    ("tuple key skip", 9_995, "ok 19992"),
    ("tuple key skip", 9_996, "ok 19994"),
    ("tuple key skip", 9_997, "ok 19996"),
    (
        "tuple key skip",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple key skip",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "big int",
        9_993,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int",
        9_994,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int",
        9_995,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int",
        9_996,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int",
        9_997,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int",
        9_998,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "big int",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "big int key",
        9_993,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int key",
        9_994,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int key",
        9_995,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int key",
        9_996,
        "ValueError: Exceeds the limit (4300 digits) for integer string conversion; use sys.set_int_max_str_digits() to increase the limit",
    ),
    (
        "big int key",
        9_997,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "big int key",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "big int key",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("identity", 9_993, "ValueError: Circular reference detected"),
    ("identity", 9_994, "ValueError: Circular reference detected"),
    ("identity", 9_995, "ValueError: Circular reference detected"),
    ("identity", 9_996, "ValueError: Circular reference detected"),
    (
        "identity",
        9_997,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "identity",
        9_998,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "identity",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "identity list",
        9_993,
        "ValueError: Circular reference detected",
    ),
    (
        "identity list",
        9_994,
        "ValueError: Circular reference detected",
    ),
    (
        "identity list",
        9_995,
        "ValueError: Circular reference detected",
    ),
    (
        "identity list",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "identity list",
        9_997,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "identity list",
        9_998,
        "RecursionError: maximum recursion depth exceeded",
    ),
    (
        "identity list",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "mixed tuple keys",
        9_993,
        "TypeError: '<' not supported between instances of 'int' and 'str'",
    ),
    (
        "mixed tuple keys",
        9_994,
        "TypeError: '<' not supported between instances of 'int' and 'str'",
    ),
    (
        "mixed tuple keys",
        9_995,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "mixed tuple keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "mixed tuple keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "mixed tuple keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "mixed tuple keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple vs int keys",
        9_993,
        "TypeError: '<' not supported between instances of 'int' and 'tuple'",
    ),
    (
        "tuple vs int keys",
        9_994,
        "TypeError: '<' not supported between instances of 'int' and 'tuple'",
    ),
    (
        "tuple vs int keys",
        9_995,
        "TypeError: '<' not supported between instances of 'int' and 'tuple'",
    ),
    (
        "tuple vs int keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "tuple vs int keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "tuple vs int keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "tuple vs int keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("nan keys sorted", 9_993, "ok 20006"),
    ("nan keys sorted", 9_994, "ok 20008"),
    ("nan keys sorted", 9_995, "ok 20010"),
    ("nan keys sorted", 9_996, "ok 20012"),
    (
        "nan keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "nan keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "nan keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "none keys sorted",
        9_993,
        "TypeError: '<' not supported between instances of 'int' and 'NoneType'",
    ),
    (
        "none keys sorted",
        9_994,
        "TypeError: '<' not supported between instances of 'int' and 'NoneType'",
    ),
    (
        "none keys sorted",
        9_995,
        "TypeError: '<' not supported between instances of 'int' and 'NoneType'",
    ),
    (
        "none keys sorted",
        9_996,
        "RecursionError: maximum recursion depth exceeded while calling a Python object",
    ),
    (
        "none keys sorted",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "none keys sorted",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "none keys sorted",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("str tuple keys", 9_993, "ok 19988"),
    ("str tuple keys", 9_994, "ok 19990"),
    ("str tuple keys", 9_995, "ok 19992"),
    (
        "str tuple keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "str tuple keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "str tuple keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "str tuple keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("char tuple keys", 9_993, "ok 19988"),
    ("char tuple keys", 9_994, "ok 19990"),
    ("char tuple keys", 9_995, "ok 19992"),
    (
        "char tuple keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "char tuple keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "char tuple keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "char tuple keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("big tuple keys", 9_993, "ok 19988"),
    ("big tuple keys", 9_994, "ok 19990"),
    ("big tuple keys", 9_995, "ok 19992"),
    (
        "big tuple keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "big tuple keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "big tuple keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "big tuple keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    ("none tuple keys", 9_993, "ok 19988"),
    ("none tuple keys", 9_994, "ok 19990"),
    ("none tuple keys", 9_995, "ok 19992"),
    (
        "none tuple keys",
        9_996,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "none tuple keys",
        9_997,
        "RecursionError: maximum recursion depth exceeded in comparison",
    ),
    (
        "none tuple keys",
        9_998,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
    (
        "none tuple keys",
        9_999,
        "RecursionError: maximum recursion depth exceeded while encoding a JSON object",
    ),
];

/// The leaf and the keywords of a case of [`LAST_DEPTHS`].
fn last_depth_case(label: &str) -> (Value, DumpsOptions<'static>) {
    fn dict(pairs: Vec<(Value, i64)>) -> Value {
        let mut dict = Dict::new();
        for (key, value) in pairs {
            dict.insert(key, Value::from(value));
        }
        Value::Dict(dict)
    }
    fn tuple(items: Vec<Value>) -> Value {
        Value::Tuple(items)
    }
    fn wrap(_: &Value) -> Result<Value, eos_coremodel::error::PyError> {
        Ok(Value::List(vec![Value::from(1)]))
    }
    fn same(_: &Value) -> Result<Value, eos_coremodel::error::PyError> {
        Ok(pyjson::argument())
    }
    fn in_list(_: &Value) -> Result<Value, eos_coremodel::error::PyError> {
        Ok(Value::List(vec![pyjson::argument()]))
    }
    let s = |text: &str| Value::from(text);
    let i = Value::from;
    let big = Value::Int(Int::Big(num_bigint::BigInt::from(10).pow(4_400)));
    let sorted = DumpsOptions {
        sort_keys: true,
        ..DumpsOptions::default()
    };
    let skipped_sorted = DumpsOptions {
        skipkeys: true,
        ..sorted.clone()
    };
    let strict = DumpsOptions {
        allow_nan: false,
        ..DumpsOptions::default()
    };
    let with = |default: JsonDefault<'static>| DumpsOptions {
        default,
        ..DumpsOptions::default()
    };
    let bytes = Value::Bytes(b"x".to_vec());
    match label {
        "bytes raise" => (bytes, DumpsOptions::default()),
        "bytes str" => (bytes, with(JsonDefault::Str)),
        "bytes fn" => (bytes, with(JsonDefault::Function(&wrap))),
        "identity" => (bytes, with(JsonDefault::Function(&same))),
        "identity list" => (bytes, with(JsonDefault::Function(&in_list))),
        "str keys sorted" => (dict(vec![(s("b"), 2), (s("a"), 1)]), sorted),
        "str keys unsorted" => (
            dict(vec![(s("b"), 2), (s("a"), 1)]),
            DumpsOptions::default(),
        ),
        "int keys sorted" => (dict(vec![(i(0), 1), (i(1), 2)]), sorted),
        "one key sorted" => (dict(vec![(s("a"), 1)]), sorted),
        "nan no allow" => (Value::Float(f64::NAN), strict),
        "nan key no allow" => (dict(vec![(Value::Float(f64::NAN), 1)]), strict),
        "inf key no allow sorted" => (
            dict(vec![
                (Value::Float(f64::INFINITY), 1),
                (Value::Float(1.0), 2),
            ]),
            DumpsOptions {
                sort_keys: true,
                ..strict
            },
        ),
        "tuple keys sorted" => (
            dict(vec![
                (tuple(vec![i(1), i(2)]), 1),
                (tuple(vec![i(1), i(3)]), 2),
            ]),
            skipped_sorted,
        ),
        "nested tuple keys sorted" => (
            dict(vec![
                (tuple(vec![tuple(vec![i(1)])]), 1),
                (tuple(vec![tuple(vec![i(2)])]), 2),
            ]),
            skipped_sorted,
        ),
        "mixed keys sorted" => (dict(vec![(i(1), 1), (s("a"), 2)]), sorted),
        "nan" => (Value::Float(f64::NAN), DumpsOptions::default()),
        "empty list" => (Value::List(Vec::new()), DumpsOptions::default()),
        "tuple key" => (dict(vec![(tuple(vec![i(1)]), 1)]), DumpsOptions::default()),
        "tuple key skip" => (
            dict(vec![(tuple(vec![i(1)]), 1)]),
            DumpsOptions {
                skipkeys: true,
                ..DumpsOptions::default()
            },
        ),
        "big int" => (big, DumpsOptions::default()),
        "big int key" => (dict(vec![(big, 1)]), DumpsOptions::default()),
        "mixed tuple keys" => (
            dict(vec![
                (tuple(vec![i(1), s("a")]), 1),
                (tuple(vec![i(1), i(2)]), 2),
            ]),
            sorted,
        ),
        "tuple vs int keys" => (dict(vec![(tuple(vec![i(1)]), 1), (i(2), 2)]), sorted),
        "nan keys sorted" => (
            dict(vec![(Value::Float(f64::NAN), 1), (Value::Float(2.0), 2)]),
            sorted,
        ),
        "none keys sorted" => (dict(vec![(Value::None, 1), (i(2), 2)]), sorted),
        "str tuple keys" => (
            dict(vec![
                (tuple(vec![s("ab"), s("x")]), 1),
                (tuple(vec![s("ab"), s("y")]), 2),
            ]),
            skipped_sorted,
        ),
        "char tuple keys" => (
            dict(vec![
                (tuple(vec![s("a"), s("x")]), 1),
                (tuple(vec![s("a"), s("y")]), 2),
            ]),
            skipped_sorted,
        ),
        "big tuple keys" => (
            dict(vec![
                (tuple(vec![i(1_000), i(1)]), 1),
                (tuple(vec![i(1_000), i(2)]), 2),
            ]),
            skipped_sorted,
        ),
        "none tuple keys" => (
            dict(vec![
                (tuple(vec![Value::None, i(1)]), 1),
                (tuple(vec![Value::None, i(2)]), 2),
            ]),
            skipped_sorted,
        ),
        other => panic!("no case {other}"),
    }
}

#[test]
fn dumps_fails_at_the_last_depths_as_python_does() {
    in_child("dumps_fails_at_the_last_depths_as_python_does", || {
        let mut differ = Vec::new();
        for (label, depth, expected) in LAST_DEPTHS {
            let (leaf, options) = last_depth_case(label);
            let mut value = leaf;
            for _ in 0..*depth {
                value = Value::List(vec![value]);
            }
            let found = match pyjson::dumps(&value, &options) {
                Ok(text) => format!("ok {}", text.chars().count()),
                Err(error) => format!("{}: {}", error.class, error.message),
            };
            if found != *expected {
                differ.push(format!("{label} | {depth} | {found} (Python: {expected})"));
            }
            eos_coremodel::owned::dispose(value);
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));
    });
}

#[test]
fn deep_tuple_keys_are_compared_without_recursion() {
    in_child("deep_tuple_keys_are_compared_without_recursion", || {
        // `{(t,): 0, (t, 1): 1}` with `t` nested 1-tuples around 0, sorted: the keys
        // compare equal down to the 0 inside `t` (two copies of it, so not the same
        // object), then by their lengths. Python at the top level of a script: `{}` up to
        // 9,996 tuples, `RecursionError` from 9,997 on; 50,000 was not measured in Python.
        let nested = |depth: usize| {
            let mut value = Value::from(0);
            for _ in 0..depth {
                value = Value::Tuple(vec![value]);
            }
            value
        };
        let options = DumpsOptions {
            skipkeys: true,
            sort_keys: true,
            ..DumpsOptions::default()
        };
        let deeper = "RecursionError: maximum recursion depth exceeded in comparison";
        for (depth, expected) in [
            (9_995, "ok {}"),
            (9_996, "ok {}"),
            (9_997, deeper),
            (OWNED, deeper),
        ] {
            for reversed in [false, true] {
                let short = Value::Tuple(vec![nested(depth)]);
                let long = Value::Tuple(vec![nested(depth), Value::from(1)]);
                let (first, second) = if reversed {
                    (long, short)
                } else {
                    (short, long)
                };
                let mut dict = Dict::new();
                dict.insert(first, Value::from(0));
                dict.insert(second, Value::from(1));
                let value = Value::Dict(dict);
                let found = match pyjson::dumps(&value, &options) {
                    Ok(text) => format!("ok {text}"),
                    Err(error) => format!("{}: {}", error.class, error.message),
                };
                assert_eq!(found, expected, "{depth} tuples, reversed: {reversed}");
                eos_coremodel::owned::dispose(value);
            }
        }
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
            let mut instance =
                model::model_construct(&class_t(), Vec::new()).expect("T has no root");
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

/// The depth of a computed field's value below the drop limit of `eos-pydantic` (30,000
/// levels on a 2 MiB stack).
const COMPUTED: usize = 20_000;

#[test]
fn a_deep_computed_field_dumps_as_python_does() {
    // Python, for a `PydanticBaseModel` whose computed field returns 20,000 nested lists:
    // `model_dump()` and `to_dict()` return them, `model_dump(mode="json")` raises
    // `ValueError: Maximum serialization depth exceeded`, `model_dump_json()` raises
    // `RecursionError: maximum recursion depth exceeded while encoding a JSON object`.
    in_child("a_deep_computed_field_dumps_as_python_does", || {
        let class = core::pydantic_base_model("P")
            .computed_field("tree", Type::Any, None, |_| lists(COMPUTED))
            .build();
        let instance = model::model_construct(&class, Vec::new()).expect("P has no root");
        for dumped in [
            core::model_dump(&instance, &DumpArgs::default()),
            core::to_dict(&instance),
        ] {
            let dumped = dumped.expect("dumped");
            let Value::Dict(fields) = &dumped else {
                panic!("a dict");
            };
            let tree = fields.get(&Value::from("tree")).expect("the tree");
            assert_eq!(core::depth(tree, 2 * COMPUTED), COMPUTED);
            dismantle(dumped);
        }
        let json = DumpArgs {
            json_mode: true,
            ..DumpArgs::default()
        };
        let error = core::model_dump(&instance, &json).expect_err("too deep");
        assert_eq!(
            (error.class, error.message.as_str()),
            ("ValueError", "Maximum serialization depth exceeded")
        );
        let error =
            core::model_dump_json(&instance, &DumpArgs::default(), None).expect_err("too deep");
        assert_eq!(
            (error.class, error.message.as_str()),
            (
                "RecursionError",
                "maximum recursion depth exceeded while encoding a JSON object"
            )
        );
        dismantle(instance);
    });
}

/// `depth` nested frozensets around the empty one.
fn frozensets(depth: usize) -> Value {
    let mut value = Value::FrozenSet(Vec::new());
    for _ in 0..depth {
        value = Value::FrozenSet(vec![value]);
    }
    value
}

#[test]
fn dumps_compares_and_prints_deep_frozensets_as_python_does() {
    // Python, with two frozensets built apart, nested 700 and 3,000 levels:
    // `json.dumps({(f, 1): 1, (g, "a"): 2}, sort_keys=True, skipkeys=True)` compares the
    // equal frozensets, then `1` and `"a"`; with `g` one level deeper the frozensets
    // decide and every key is left out; `json.dumps([f], default=str)` writes `str(f)`.
    for depth in [700, 3_000] {
        let sorted = DumpsOptions {
            sort_keys: true,
            skipkeys: true,
            ..DumpsOptions::default()
        };
        let keyed = |deeper: usize| {
            let mut dict = Dict::new();
            dict.insert(
                Value::Tuple(vec![frozensets(depth), Value::from(1)]),
                Value::from(1),
            );
            dict.insert(
                Value::Tuple(vec![frozensets(depth + deeper), Value::from("a")]),
                Value::from(2),
            );
            Value::Dict(dict)
        };
        assert_eq!(
            encoding_outcome(pyjson::dumps(&keyed(0), &sorted)),
            "TypeError: '<' not supported between instances of 'str' and 'int'"
        );
        assert_eq!(encoding_outcome(pyjson::dumps(&keyed(1), &sorted)), "ok {}");
        let printed = DumpsOptions {
            default: JsonDefault::Str,
            ..DumpsOptions::default()
        };
        let expected = format!(
            "ok [\"{}frozenset(){}\"]",
            "frozenset({".repeat(depth),
            "})".repeat(depth)
        );
        assert_eq!(
            encoding_outcome(pyjson::dumps(
                &Value::List(vec![frozensets(depth)]),
                &printed
            )),
            expected
        );
    }
}

/// `ok <text>` or `<class>: <message>`.
fn encoding_outcome(result: Result<String, eos_coremodel::error::PyError>) -> String {
    match result {
        Ok(text) => format!("ok {text}"),
        Err(error) => format!("{}: {}", error.class, error.message),
    }
}
