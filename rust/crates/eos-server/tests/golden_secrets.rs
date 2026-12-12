//! Replays the golden cases of `parity/targets/serversecrets.py`, and checks the depth
//! bound on a thread with a 2 MiB stack.

mod common;

use std::sync::Arc;

use common::{Registry, decode, encode};
use eos_parity::{Case, Error, Map, Report, Value as Golden};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};
use eos_server::secrets::{self, MAX_NESTING};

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
                EnumClass::new("Code", EnumKind::IntMixin, vec![("A", Value::from(5))]),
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

/// A chain of `depth` containers around `leaf`, built without recursion.
fn deep(depth: usize, kinds: &str, key: &Value, leaf: Value) -> Value {
    let kinds: Vec<char> = kinds.chars().collect();
    let mut value = leaf;
    for level in (0..depth).rev() {
        value = if kinds[level % kinds.len()] == 'd' {
            let mut dict = Dict::new();
            dict.insert(key.clone(), value);
            Value::Dict(dict)
        } else {
            Value::List(vec![value])
        };
    }
    value
}

/// Drops a chain level by level: dropping a `Value` recurses (eos-pydantic).
fn dismantle(mut value: Value) {
    loop {
        value = match value {
            Value::Dict(dict) => match dict.into_pairs().pop() {
                Some((_, inner)) => inner,
                None => return,
            },
            Value::List(mut items) => match items.pop() {
                Some(inner) => inner,
                None => return,
            },
            _ => return,
        };
    }
}

/// `_decode`: the value of an argument.
fn value_of(golden: &Golden, enums: &Enums) -> Result<Value, Error> {
    match golden {
        Golden::Map(map) if map.contains_key("depth") => {
            let field = |k: &str| map.get(k).ok_or_else(|| setup(k));
            let depth = usize::try_from(field("depth")?.as_i64()?).map_err(setup)?;
            let leaf = value_of(field("leaf")?, enums)?;
            Ok(deep(
                depth,
                field("kinds")?.as_str()?,
                &Value::from(field("key")?.as_str()?),
                leaf,
            ))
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

/// `_chain`: the kinds and keys of a chain and the value inside it.
fn chain(value: &Value) -> Golden {
    let mut kinds = String::new();
    let mut keys = Vec::new();
    let mut at = value;
    loop {
        match at {
            Value::Dict(dict) if dict.len() == 1 => {
                kinds.push('d');
                let Some((key, inner)) = dict.iter().next() else {
                    break;
                };
                keys.push(encode(key));
                at = inner;
            }
            Value::List(items) if items.len() == 1 => {
                kinds.push('l');
                at = &items[0];
            }
            _ => break,
        }
    }
    let mut map = Map::new();
    map.insert("kinds", Golden::Str(kinds));
    map.insert("keys", Golden::List(keys));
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

/// The bound holds on a 2 MiB stack: 900 containers are copied, 901 and a hundred
/// thousand raise `RecursionError`, and nothing overflows the stack.
#[test]
fn depth_is_bounded_on_a_small_stack() {
    assert_eq!(MAX_NESTING, 900, "the bound PORTING.md states");
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(|| {
        let key = Value::from("token");
        for kinds in ["d", "l", "dl"] {
            for function in [secrets::redact, secrets::strip_masked] {
                let at_bound = deep(900, kinds, &key, Value::from("x"));
                let copied = function(&at_bound);
                assert!(copied.is_ok(), "{kinds}: {copied:?}");
                if let Ok(copied) = copied {
                    dismantle(copied);
                }
                dismantle(at_bound);
                for depth in [901, 100_000] {
                    let too_deep = deep(depth, kinds, &key, Value::from("x"));
                    let error = function(&too_deep).err();
                    assert_eq!(
                        error.as_ref().map(|e| (e.class, e.message.as_str())),
                        Some(("RecursionError", "maximum recursion depth exceeded")),
                        "{kinds}, {depth}"
                    );
                    dismantle(too_deep);
                }
            }
        }
    });
    let joined = worker.map(std::thread::JoinHandle::join);
    assert!(matches!(joined, Ok(Ok(()))), "the worker failed");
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
