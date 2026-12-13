//! Replays the golden cases of `parity/targets/serversecrets.py`, and checks on a thread
//! with a 2 MiB stack that no depth of input exhausts the stack.

mod common;

use std::sync::Arc;

use common::{Registry, decode, encode};
use eos_parity::{Case, Error, Map, Report, Value as Golden};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Int, PyErrorValue, Value, try_py_eq};
use eos_server::secrets;
use num_bigint::BigInt;

fn setup(what: impl std::fmt::Display) -> Error {
    Error::Value(format!("setup: {what}"))
}

/// The enum classes of the target (`ENUMS`).
struct Enums {
    classes: Vec<Arc<EnumClass>>,
}

impl Enums {
    fn new() -> Self {
        Self {
            classes: vec![
                EnumClass::new("Kind", EnumKind::Plain, vec![("API_TOKEN", Value::from(1))]),
                EnumClass::new(
                    "Name",
                    EnumKind::StrEnum,
                    vec![("T", Value::from("api_token")), ("D", Value::from("DSN"))],
                ),
                EnumClass::new(
                    "Mixed",
                    EnumKind::StrMixin,
                    vec![
                        ("T", Value::from("token")),
                        ("P", Value::from("x_password")),
                    ],
                ),
                EnumClass::new("Code", EnumKind::IntEnum, vec![("A", Value::from(5))]),
                EnumClass::new(
                    "IntMixed",
                    EnumKind::IntMixin,
                    vec![("API_TOKEN", Value::from(1)), ("OTHER", Value::from(2))],
                ),
            ],
        }
    }

    fn member(&self, class: &str, name: &str) -> Result<Value, Error> {
        self.classes
            .iter()
            .find(|c| c.name == class)
            .map(|c| c.member(name))
            .ok_or_else(|| setup(format!("enum {class}")))
    }
}

/// One container around a value: `d` a dict `{key: value}`, `l` a list, `t` a tuple, `f`
/// a frozenset.
fn wrap(letter: char, key: &Value, value: Value) -> Value {
    match letter {
        'd' => {
            let mut dict = Dict::new();
            dict.insert(key.clone(), value);
            Value::Dict(dict)
        }
        'l' => Value::List(vec![value]),
        't' => Value::Tuple(vec![value]),
        _ => Value::FrozenSet(vec![value]),
    }
}

/// A chain of `depth` containers around `leaf`, the letters `first` and then `kinds` in
/// turn from the outside, built without recursion.
fn deep(depth: usize, first: &str, kinds: &str, key: &Value, leaf: Value) -> Value {
    let letters: Vec<char> = first
        .chars()
        .chain(kinds.chars().cycle())
        .take(depth)
        .collect();
    let mut value = leaf;
    for &letter in letters.iter().rev() {
        value = wrap(letter, key, value);
    }
    value
}

/// Drops a value without recursion: dropping a `Value` recurses (eos-pydantic).
fn dismantle(value: Value) {
    let mut todo = vec![value];
    while let Some(value) = todo.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                todo.extend(items);
            }
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    todo.push(key);
                    todo.push(item);
                }
            }
            Value::Model(model) => {
                let model = *model;
                let pairs = model
                    .dict
                    .into_iter()
                    .chain(model.extra.into_iter().flatten())
                    .chain(model.private.into_iter().flatten());
                todo.extend(pairs.map(|(_, item)| item));
            }
            _ => {}
        }
    }
}

/// `repr(text)` of a `str` of printable ASCII, tabs and line ends: in single quotes unless
/// the text holds a single quote and no double quote, `\\` and the quote escaped.
fn str_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            other => panic!("no repr of {other:?} here"),
        }
    }
    out.push(quote);
    out
}

/// `_decode`: the value of an argument.
fn value_of(golden: &Golden, enums: &Enums) -> Result<Value, Error> {
    match golden {
        Golden::Map(map) if map.contains_key("depth") => {
            let field = |k: &str| map.get(k).ok_or_else(|| setup(k));
            let depth = usize::try_from(field("depth")?.as_i64()?).map_err(setup)?;
            let first = match map.get("first") {
                Some(first) => first.as_str()?,
                None => "",
            };
            let leaf = value_of(field("leaf")?, enums)?;
            let key = value_of(field("key")?, enums)?;
            let mut value = deep(depth, first, field("kinds")?.as_str()?, &key, leaf);
            if let Some(as_key) = map.get("as_key") {
                let mut dict = Dict::new();
                dict.insert(value, value_of(as_key, enums)?);
                value = Value::Dict(dict);
            }
            if let Some(outer) = map.get("outer") {
                let outer = usize::try_from(outer.as_i64()?).map_err(setup)?;
                value = deep(outer, "", "d", &Value::from("a"), value);
            }
            Ok(value)
        }
        Golden::Map(map) => {
            let mut dict = Dict::new();
            for key in map.keys() {
                let item = map.get(key).ok_or_else(|| setup(key))?;
                dict.insert(Value::from(key.as_str()), value_of(item, enums)?);
            }
            Ok(Value::Dict(dict))
        }
        Golden::List(items) => match items.split_first() {
            Some((Golden::Str(tag), rest)) => match tag.as_str() {
                "enum" => enums.member(rest[0].as_str()?, rest[1].as_str()?),
                "exception" => {
                    let class = rest[0].as_str()?;
                    let argument = rest[1].as_str()?;
                    // `str(exception)` of one argument: the argument, of a `KeyError` its
                    // `repr`.
                    let message = match class {
                        "KeyError" => str_repr(argument),
                        "ValueError" => argument.to_owned(),
                        other => return Err(setup(format!("exception class {other}"))),
                    };
                    Ok(Value::Exception(PyErrorValue {
                        class: class.to_owned(),
                        message,
                    }))
                }
                "pow10" => {
                    let exponent = u32::try_from(rest[0].as_i64()?).map_err(setup)?;
                    let big = BigInt::from(10).pow(exponent) + rest[1].as_i64()?;
                    Ok(Value::Int(Int::from_big(big * rest[2].as_i64()?)))
                }
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in rest {
                        let pair = pair.as_list()?;
                        dict.insert(value_of(&pair[0], enums)?, value_of(&pair[1], enums)?);
                    }
                    Ok(Value::Dict(dict))
                }
                "list" => Ok(Value::List(
                    rest.iter()
                        .map(|item| value_of(item, enums))
                        .collect::<Result<_, _>>()?,
                )),
                "tuple" => Ok(Value::Tuple(
                    rest.iter()
                        .map(|item| value_of(item, enums))
                        .collect::<Result<_, _>>()?,
                )),
                _ => Ok(decode(golden, &Registry::default())),
            },
            _ => Ok(decode(golden, &Registry::default())),
        },
        other => Ok(decode(other, &Registry::default())),
    }
}

/// `_runs`: appends an item to runs of equal items.
fn push_run(runs: &mut Vec<(Golden, i64)>, item: Golden) {
    match runs.last_mut() {
        Some((last, count)) if *last == item => *count += 1,
        _ => runs.push((item, 1)),
    }
}

fn runs_out(runs: Vec<(Golden, i64)>) -> Golden {
    Golden::List(
        runs.into_iter()
            .map(|(item, count)| Golden::List(vec![item, Golden::Int(count)]))
            .collect(),
    )
}

/// `_chain`: the kinds and keys of a chain, as runs, and the value inside it.
fn chain(value: &Value) -> Golden {
    let mut kinds = Vec::new();
    let mut keys = Vec::new();
    let mut at = value;
    loop {
        let (letter, inner) = match at {
            Value::Dict(dict) if dict.len() == 1 => {
                let Some((key, inner)) = dict.iter().next() else {
                    break;
                };
                let key = if matches!(key, Value::Tuple(_) | Value::FrozenSet(_)) {
                    let mut map = Map::new();
                    map.insert("chain", chain(key));
                    Golden::Map(map)
                } else {
                    encode(key)
                };
                push_run(&mut keys, key);
                ('d', inner)
            }
            Value::List(items) if items.len() == 1 => ('l', &items[0]),
            Value::Tuple(items) if items.len() == 1 => ('t', &items[0]),
            Value::FrozenSet(items) if items.len() == 1 => ('f', &items[0]),
            _ => break,
        };
        push_run(&mut kinds, Golden::Str(letter.to_string()));
        at = inner;
    }
    let mut map = Map::new();
    map.insert("kinds", runs_out(kinds));
    map.insert("keys", runs_out(keys));
    map.insert("leaf", encode(at));
    Golden::Map(map)
}

fn is_deep(golden: &Golden) -> bool {
    matches!(golden, Golden::Map(map) if map.contains_key("depth"))
}

fn replay_tree(
    name: &str,
    function: fn(&Value) -> Result<Value, eos_server::Error>,
) -> Result<(), Error> {
    let enums = Enums::new();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let arg = call.arg("obj")?;
        let obj = value_of(arg, &enums)?;
        let outcome = function(&obj).map(|result| {
            let golden = if is_deep(arg) {
                chain(&result)
            } else {
                encode(&result)
            };
            dismantle(result);
            golden
        });
        dismantle(obj);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_secret_key() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("server/secrets/is_secret_key")?.calls {
        let name = call.arg("name")?.as_str()?;
        report.add(call.compare_result(Golden::Bool(secrets::is_secret_key(name))));
    }
    report.finish();
    Ok(())
}

#[test]
fn mask_value() -> Result<(), Error> {
    let enums = Enums::new();
    let mut report = Report::new();
    for call in &Case::load("server/secrets/mask_value")?.calls {
        let key = call.arg("key")?.as_str()?;
        let value = value_of(call.arg("value")?, &enums)?;
        report.add(call.compare_result(encode(&secrets::mask_value(key, &value))));
    }
    report.finish();
    Ok(())
}

/// `_bits` of the target.
fn bits(c: char) -> i64 {
    const PASSWORD: &str = "password";
    let masked = |text: &str| -> String {
        match secrets::mask_value("dsn", &Value::from(text)) {
            Value::Str(out) => out,
            other => format!("{other:?}"),
        }
    };
    let mut word = 0;
    let first = format!("x{c}password=1");
    if masked(&first) != first {
        word |= 1;
    }
    for (k, _) in PASSWORD.char_indices() {
        let text = format!("?{}{c}{}=1", &PASSWORD[..k], &PASSWORD[k + 1..]);
        if masked(&text) != text {
            word |= 2 << k;
        }
    }
    if masked(&format!("password='\\{c}' z")) == "password=*** z" {
        word |= 1 << 9;
    }
    word
}

#[test]
fn mask_value_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("server/secrets/mask_value_each")?.calls {
        let first = u32::try_from(call.arg("first")?.as_i64()?).map_err(setup)?;
        let last = u32::try_from(call.arg("last")?.as_i64()?).map_err(setup)?;
        let mut runs: Vec<Golden> = Vec::new();
        let mut current = None;
        // `char::from_u32` skips the surrogates, as the target does.
        for c in (first..=last).filter_map(char::from_u32) {
            let word = bits(c);
            if current != Some(word) {
                current = Some(word);
                runs.push(Golden::List(vec![
                    Golden::Int(i64::from(u32::from(c))),
                    Golden::Int(word),
                ]));
            }
        }
        report.add(call.compare_result(Golden::List(runs)));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_masked() -> Result<(), Error> {
    let enums = Enums::new();
    let mut report = Report::new();
    for call in &Case::load("server/secrets/is_masked")?.calls {
        let key = call.arg("key")?.as_str()?;
        let value = value_of(call.arg("value")?, &enums)?;
        report.add(call.compare_result(Golden::Bool(secrets::is_masked(key, &value))));
    }
    report.finish();
    Ok(())
}

#[test]
fn redact() -> Result<(), Error> {
    replay_tree("server/secrets/redact", secrets::redact)
}

#[test]
fn strip_masked() -> Result<(), Error> {
    replay_tree("server/secrets/strip_masked", secrets::strip_masked)
}

/// Runs `check` on a thread with a 2 MiB stack.
fn on_small_stack(check: impl FnOnce() + Send + 'static) {
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(check);
    let joined = worker.map(std::thread::JoinHandle::join);
    assert!(matches!(joined, Ok(Ok(()))), "the worker failed");
}

type Walk = fn(&Value) -> Result<Value, eos_server::Error>;

/// The outcome of a walk over a value, as class and message or the chain of the result.
fn outcome(function: Walk, value: Value) -> Result<Golden, (&'static str, String)> {
    let result = function(&value);
    dismantle(value);
    match result {
        Ok(copy) => {
            let golden = chain(&copy);
            dismantle(copy);
            Ok(golden)
        }
        Err(error) => Err((error.class, error.message)),
    }
}

fn recursion(message: &str) -> Result<Golden, (&'static str, String)> {
    Err(("RecursionError", message.to_owned()))
}

const FRAMES: &str = "maximum recursion depth exceeded";
const REPR: &str = "maximum recursion depth exceeded while getting the repr of an object";

/// Chains of dicts, of lists and of a dict around lists: copied up to the frames of the
/// server's handlers (993 containers for `redact`, 994 for `strip_masked`), refused one
/// level deeper and a hundred thousand deep, on a 2 MiB stack.
#[test]
fn containers_on_a_small_stack() {
    on_small_stack(|| {
        for (function, bound) in [(secrets::redact as Walk, 993), (secrets::strip_masked, 994)] {
            for (first, kinds) in [("", "d"), ("", "l"), ("d", "l"), ("", "dl")] {
                let key = Value::from("a");
                let at_bound = outcome(function, deep(bound, first, kinds, &key, "x".into()));
                assert!(at_bound.is_ok(), "{first}{kinds}: {at_bound:?}");
                for depth in [bound + 1, 100_000] {
                    let too_deep = deep(depth, first, kinds, &key, "x".into());
                    assert_eq!(
                        outcome(function, too_deep),
                        recursion(FRAMES),
                        "{kinds} {depth}"
                    );
                }
            }
        }
    });
}

/// Tuples are leaves, returned as they are at any depth, also under a secret key; a key
/// that is a chain of tuples is copied up to 9994 levels of `repr` and refused beyond.
#[test]
fn tuples_on_a_small_stack() {
    on_small_stack(|| {
        for function in [secrets::redact as Walk, secrets::strip_masked] {
            for (first, key) in [("", "a"), ("d", "a"), ("d", "token")] {
                let key = Value::from(key);
                let leaf = deep(100_001, first, "t", &key, "leaf".into());
                let copied = outcome(function, leaf);
                assert!(copied.is_ok(), "{first} {key:?}: {copied:?}");
            }
            for (depth, expected) in [(9994, None), (9995, Some(REPR)), (100_000, Some(REPR))] {
                let mut dict = Dict::new();
                dict.insert(
                    deep(depth, "", "t", &Value::None, "leaf".into()),
                    "x".into(),
                );
                let got = outcome(function, Value::Dict(dict));
                match expected {
                    None => assert!(got.is_ok(), "key of {depth}: {got:?}"),
                    Some(message) => assert_eq!(got, recursion(message), "key of {depth}"),
                }
            }
        }
    });
}

/// The input is never changed: a copy compares equal to the original afterwards.
#[test]
fn copies_leave_the_input_alone() -> Result<(), Error> {
    let enums = Enums::new();
    for name in ["server/secrets/redact", "server/secrets/strip_masked"] {
        for call in &Case::load(name)?.calls {
            let arg = call.arg("obj")?;
            if is_deep(arg) {
                continue;
            }
            let obj = value_of(arg, &enums)?;
            let before = encode(&obj);
            let _ = secrets::redact(&obj);
            let _ = secrets::strip_masked(&obj);
            assert_eq!(encode(&obj), before, "{}", call.place());
        }
    }
    Ok(())
}

/// A dict of two keys nested `depth` deep that agree down to their leaves, `kinds` the
/// containers of the keys, under a tuple if `in_leaf`.
fn two_deep_keys(depth: usize, kinds: &str, leaves: [Value; 2], in_leaf: bool) -> Value {
    let mut dict = Dict::new();
    for (i, leaf) in leaves.into_iter().enumerate() {
        dict.insert(
            deep(depth, "", kinds, &Value::from("k"), leaf),
            Value::from(i64::try_from(i).unwrap_or(0)),
        );
    }
    if in_leaf {
        Value::Tuple(vec![Value::Dict(dict)])
    } else {
        Value::Dict(dict)
    }
}

const COMPARED: &str =
    "a dict of two keys compared deeper than 500 levels or past the frames left is not ported";

/// Whether a walk returns a value equal to its input, or the error it raises.
fn kept(function: Walk, input: Value) -> Result<bool, (&'static str, String)> {
    let outcome = match function(&input) {
        Ok(copy) => {
            let equal = try_py_eq(&copy, &input) == Ok(true);
            dismantle(copy);
            Ok(equal)
        }
        Err(error) => Err((error.class, error.message)),
    };
    dismantle(input);
    outcome
}

/// Python compares two keys of a dict only where their hashes are equal, as eos-pydantic's
/// `Dict` does: two keys of 501 or 4000 nested tuples or frozensets around `"a"` and `"b"`
/// are returned with both entries, on a 2 MiB stack. Keys the port compares are refused
/// past 500 levels in a dict that is walked, and cloned in a dict inside a tuple, which
/// Python returns as it is: tuples around -1 and -2, whose hashes are equal, and lists
/// and dicts, which have no hash (no key of Python's).
#[test]
fn compared_keys_on_a_small_stack() {
    on_small_stack(|| {
        let around = |a: i64, b: i64| [Value::from(a), Value::from(b)];
        for function in [secrets::redact as Walk, secrets::strip_masked] {
            for kinds in ["t", "f"] {
                for depth in [500, 501, 4000] {
                    for in_leaf in [false, true] {
                        let leaves = [Value::from("a"), Value::from("b")];
                        let input = two_deep_keys(depth, kinds, leaves, in_leaf);
                        let got = kept(function, input);
                        assert_eq!(got, Ok(true), "{kinds} {depth} {in_leaf}");
                    }
                }
            }
            for (kinds, leaves) in [
                ("t", around(-1, -2)),
                ("d", around(0, 1)),
                ("l", around(0, 1)),
            ] {
                for in_leaf in [false, true] {
                    let at_bound = two_deep_keys(500, kinds, leaves.clone(), in_leaf);
                    assert_eq!(kept(function, at_bound), Ok(true), "{kinds} {in_leaf}");
                    let too_deep = two_deep_keys(501, kinds, leaves.clone(), in_leaf);
                    let expected = if in_leaf {
                        Ok(true)
                    } else {
                        Err(("NotImplementedError", COMPARED.to_owned()))
                    };
                    assert_eq!(kept(function, too_deep), expected, "{kinds} {in_leaf}");
                }
            }
        }
    });
}

/// A frozen model `M(i)` with a private attribute `_priv`, as `class M(BaseModel,
/// frozen=True)` with `i: int` and `_priv` of the reviewer's input.
fn frozen_model(i: i64, private: Value, shown: bool) -> Value {
    use eos_pydantic::schema::{Config, Field, ModelBuilder, Type};
    use eos_pydantic::value::ModelInstance;
    let mut field = Field::required();
    field.repr = shown;
    let class = ModelBuilder::new("M")
        .config(Config {
            frozen: true,
            ..Config::default()
        })
        .field("i", Type::Int, field)
        .private_attr("_priv", || Value::None)
        .build();
    Value::Model(Box::new(ModelInstance {
        class,
        dict: vec![("i".into(), i.into())],
        fields_set: vec!["i".into()],
        extra: None,
        private: Some(vec![("_priv".into(), private)]),
    }))
}

/// Two model keys whose private attributes hold `depth` nested tuples around 0 and 1:
/// Python returns both entries, its hashes of `M(i=0)` and `M(i=1)` differ. eos-pydantic
/// computes no hash of a model, so its `Dict` compares the two keys, and the walk refuses
/// before it builds the dict, on a 2 MiB stack.
#[test]
fn private_attributes_of_keys_on_a_small_stack() {
    for depth in [12_000, 50_000] {
        let mut dict = Dict::new();
        for i in [0, 1] {
            let private = deep(depth, "", "t", &Value::None, i.into());
            dict.insert(frozen_model(i, private, true), (i + 1).into());
        }
        let input = Value::Dict(dict);
        on_small_stack(move || {
            for function in [secrets::redact as Walk, secrets::strip_masked] {
                let got = function(&input).map(dismantle);
                assert_eq!(
                    got.map_err(|error| (error.class, error.message)),
                    Err(("NotImplementedError", COMPARED.to_owned())),
                    "{depth}"
                );
            }
            dismantle(input);
        });
    }
}

/// `models` frozen models `M(i=1)` nested through their private attribute around `leaf`.
fn model_chain(models: usize, leaf: Value) -> Value {
    (0..models).fold(leaf, |inner, _| frozen_model(1, inner, true))
}

/// Two keys of `k` nested models that agree down to 0 and 1, in the innermost of `depth`
/// nested dicts: their hashes are equal, and Python's comparison runs `BaseModel.__eq__`
/// for each model, one frame each above the dict that holds them (measured with Python:
/// the deepest dict that returns is `k - 1` levels nearer the top than one of two str
/// keys). Up to the frames left the port returns both entries, one level deeper it
/// refuses where Python raises `RecursionError`.
#[test]
fn compared_model_keys_near_the_frame_limit() {
    on_small_stack(|| {
        for (function, frames) in [
            (secrets::redact as Walk, secrets::REDACT_FRAMES),
            (secrets::strip_masked, secrets::STRIP_FRAMES),
        ] {
            for models in [8, 20] {
                // The innermost dict runs at frame `depth`; the last model at `depth + k`.
                for (depth, expected) in [
                    (frames - models, Ok(true)),
                    (
                        frames - models + 1,
                        Err(("NotImplementedError", COMPARED.to_owned())),
                    ),
                ] {
                    let mut keys = Dict::new();
                    keys.insert(model_chain(models, 0.into()), 1.into());
                    keys.insert(model_chain(models, 1.into()), 2.into());
                    let input = deep(depth - 1, "", "d", &Value::from("a"), Value::Dict(keys));
                    assert_eq!(kept(function, input), expected, "{models} {depth}");
                }
            }
        }
    });
}

/// `{M(i=10**4300): "ok"}` with `i: int = Field(repr=False)`: `str(key)` writes no field,
/// so Python returns the dict, the int kept; with the field shown its `repr` raises.
#[test]
fn fields_left_out_of_the_repr() {
    let big = Int::from_big(format!("1{}", "0".repeat(4300)).parse().expect("an int"));
    for function in [secrets::redact as Walk, secrets::strip_masked] {
        for (shown, expected) in [(false, None), (true, Some("ValueError"))] {
            let mut dict = Dict::new();
            let key = frozen_model(0, Value::None, shown);
            let Value::Model(mut model) = key else {
                panic!("a model")
            };
            model.dict = vec![("i".into(), Value::Int(big.clone()))];
            dict.insert(Value::Model(model.clone()), "ok".into());
            let got = function(&Value::Dict(dict));
            match expected {
                None => {
                    let Ok(Value::Dict(copy)) = &got else {
                        panic!("{shown}: {got:?}")
                    };
                    let pairs: Vec<_> = copy.iter().collect();
                    assert_eq!(pairs.len(), 1);
                    let (Value::Model(kept), Value::Str(item)) = pairs[0] else {
                        panic!("{shown}: {got:?}")
                    };
                    assert_eq!(item, "ok");
                    assert!(
                        eos_pydantic::value::model_eq(kept, &model),
                        "the field is copied"
                    );
                }
                Some(class) => {
                    assert_eq!(got.map(|_| ()).map_err(|error| error.class), Err(class));
                }
            }
        }
    }
}

/// `datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)`.
fn epoch() -> Value {
    let golden = Golden::List(vec![
        Golden::Str("datetime".into()),
        Golden::Str("stdlib".into()),
        Golden::List([1970, 1, 1, 0, 0, 0, 0].map(Golden::Int).to_vec()),
        Golden::Int(0),
        Golden::List(vec![
            Golden::Str("timezone".into()),
            Golden::Int(0),
            Golden::Null,
        ]),
    ]);
    decode(&golden, &Registry::default())
}

const EXT: &str = "an extension object in a dict key within 100 levels or 50 frames of the \
                   recursion limits is not ported";

/// The `str` and `repr` of an extension object run C levels and Python frames that differ
/// by class and value (the recorder's `extension key` cases), which this port does not
/// count: within 100 levels of `REPR_LEVELS` or 50 frames of the walk's frames it refuses.
#[test]
fn extension_keys_near_the_limits() {
    on_small_stack(|| {
        for (function, frames) in [
            (secrets::redact as Walk, secrets::REDACT_FRAMES),
            (secrets::strip_masked, secrets::STRIP_FRAMES),
        ] {
            for (depth, refused) in [(9894, false), (9895, true), (9994, true)] {
                let mut dict = Dict::new();
                dict.insert(deep(depth, "", "t", &Value::None, epoch()), "item".into());
                let got = outcome(function, Value::Dict(dict));
                if refused {
                    assert_eq!(got, Err(("NotImplementedError", EXT.to_owned())), "{depth}");
                } else {
                    assert!(got.is_ok(), "tuples {depth}: {got:?}");
                }
            }
            // A dict of the key inside `depth` lists runs `is_secret_key` at frame
            // `depth + 2`, its own walk at `depth + 1`.
            let last = frames - 52;
            for (depth, refused) in [(last, false), (last + 1, true)] {
                let mut dict = Dict::new();
                dict.insert(epoch(), 1.into());
                let got = outcome(
                    function,
                    deep(depth, "", "l", &Value::None, Value::Dict(dict)),
                );
                if refused {
                    assert_eq!(got, Err(("NotImplementedError", EXT.to_owned())), "{depth}");
                } else {
                    assert!(got.is_ok(), "lists {depth}: {got:?}");
                }
            }
        }
    });
}

/// A frozen `M(i=2)` at the bottom of a key of 9988 nested tuples is read; of 9989 it
/// raises where `repr(model)` calls its fields' `repr` (measured with Python at the
/// server's depth), six levels below the model.
#[test]
fn model_key_at_the_repr_bound() {
    on_small_stack(|| {
        for function in [secrets::redact as Walk, secrets::strip_masked] {
            for (depth, expected) in [
                (9988, None),
                (
                    9989,
                    Some("maximum recursion depth exceeded while calling a Python object"),
                ),
            ] {
                let mut dict = Dict::new();
                let key = deep(
                    depth,
                    "",
                    "t",
                    &Value::None,
                    frozen_model(2, Value::None, true),
                );
                dict.insert(key, "item".into());
                let got = outcome(function, Value::Dict(dict));
                match expected {
                    None => assert!(got.is_ok(), "{depth}: {got:?}"),
                    Some(message) => assert_eq!(got, recursion(message), "{depth}"),
                }
            }
        }
    });
}

/// A model leaf is returned as it is, its private attributes included (Python returns the
/// same object, `_priv` 42).
#[test]
fn private_attributes_of_a_model_leaf() {
    for function in [secrets::redact as Walk, secrets::strip_masked] {
        let model = frozen_model(0, 42.into(), true);
        let Ok(Value::Model(copy)) = function(&model) else {
            panic!("a model")
        };
        let private = copy.private.as_deref().unwrap_or_default();
        assert!(
            matches!(private, [(name, Value::Int(Int::Small(42)))] if name == "_priv"),
            "{private:?}"
        );
    }
}

/// `{Path("token"): "test"}`: `str()` of the path is `token`, a secret name, and the path
/// has no `lower()`.
#[test]
fn path_key() {
    use eos_pydantic::ext::PathObject;
    for function in [secrets::redact as Walk, secrets::strip_masked] {
        let mut dict = Dict::new();
        dict.insert(PathObject::new("token", true).value(), "test".into());
        let got = function(&Value::Dict(dict)).map(|_| ());
        assert_eq!(
            got.map_err(|error| (error.class, error.message)),
            Err((
                "AttributeError",
                "'PosixPath' object has no attribute 'lower'".to_owned()
            ))
        );
    }
}
