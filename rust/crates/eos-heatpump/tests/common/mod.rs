//! The golden form of pydantic's values and outcomes (`parity/pydanticcodec.py`), copied from
//! the tests of `eos-pydantic` without their stand-in types, and the classes of the heat-pump
//! cases.

#![allow(dead_code)] // each test file uses some of them

pub mod describe;

use std::collections::HashMap;
use std::sync::Arc;

use eos_parity::{Call, Map, Value as Golden};

/// The reason to skip a recorded call labelled `set table: ...`: Python's answer is
/// determined by the table of its `set` (the slots the numbers take before the NaN), which
/// the port does not model; it refuses because some order of the set gives another result
/// (`rust/PORTING.md`, section `eos-heatpump`).
pub const SET_TABLE_NOT_MODELLED: &str = "SET_TABLE_NOT_MODELLED: the set orders CPython can \
     produce follow its table, which the port does not model";

/// Skips `call` with [`SET_TABLE_NOT_MODELLED`] if its label marks it and the port refuses
/// it with `Unported`; `true` if skipped.
pub fn skip_set_table<T>(call: &Call, result: &Result<T, eos_heatpump::error::Error>) -> bool {
    let skip = call.label.contains("set table:")
        && matches!(result, Err(eos_heatpump::error::Error::Unported(_)));
    if skip {
        call.skip(SET_TABLE_NOT_MODELLED);
    }
    skip
}
use eos_pydantic::errors::ValidationError;
use eos_pydantic::ext::{PathObject, UuidObject};
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::value::{Dict, EnumClass, Int, ModelInstance, Value, py_set};
use num_bigint::BigInt;

/// The classes a case names.
#[derive(Default)]
pub struct Registry {
    /// The model classes by name.
    pub models: HashMap<String, Arc<ModelClass>>,
    /// The enum classes by name.
    pub enums: HashMap<String, Arc<EnumClass>>,
    /// Whether the outcomes leave `__pydantic_private__` out (random values in EOS).
    pub omit_private: bool,
}

impl Registry {
    /// Adds model classes.
    pub fn add(&mut self, classes: &[&Arc<ModelClass>]) {
        for class in classes {
            self.models.insert(class.name.clone(), Arc::clone(class));
        }
    }

    /// Returns the model class of the given name.
    pub fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.models
            .get(name)
            .unwrap_or_else(|| panic!("no model {name}"))
    }
}

/// An exception other than `ValidationError`, for comparing with a recorded raise.
#[derive(Debug)]
pub struct Raised {
    class: &'static str,
    message: String,
}

impl std::fmt::Display for Raised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl eos_numeric::PyException for Raised {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

/// A `ValidationError` as a recorded raise compares it: its class and `str()`.
pub fn raised_validation(error: &eos_pydantic::errors::ValidationError) -> Raised {
    Raised {
        class: "ValidationError",
        message: error.to_string(),
    }
}

fn raised(error: &eos_pydantic::value::PyErrorValue) -> Raised {
    let class = match error.class.as_str() {
        "ValueError" => "ValueError",
        "TypeError" => "TypeError",
        "AttributeError" => "AttributeError",
        "AssertionError" => "AssertionError",
        "OSError" => "OSError",
        "PydanticUserError" => "PydanticUserError",
        "RecursionError" => "RecursionError",
        _ => "Exception",
    };
    Raised {
        class,
        message: error.message.clone(),
    }
}

// --------------------------------------------------------------------------------------
// Decoding
// --------------------------------------------------------------------------------------

/// Returns the value of an encoded input.
pub fn decode(golden: &Golden, registry: &Registry) -> Value {
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::Bytes(bytes) => Value::Bytes(bytes.clone()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter()
                .map(|(k, v)| (k.clone(), decode(v, registry)))
                .collect(),
        )),
        Golden::List(items) => {
            let Some((Golden::Str(tag), items)) = items.split_first() else {
                panic!("an untagged list in a golden value");
            };
            let all = |items: &[Golden]| {
                items
                    .iter()
                    .map(|i| decode(i, registry))
                    .collect::<Vec<_>>()
            };
            match tag.as_str() {
                "int" => Value::Int(Int::from_big(
                    items[0]
                        .as_str()
                        .expect("decimal")
                        .parse::<BigInt>()
                        .expect("an int"),
                )),
                "list" => Value::List(all(items)),
                "tuple" => Value::Tuple(all(items)),
                "set" => Value::Set(py_set(all(items))),
                "frozenset" => Value::FrozenSet(py_set(all(items))),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in items {
                        let pair = pair.as_list().expect("a pair");
                        dict.insert(decode(&pair[0], registry), decode(&pair[1], registry));
                    }
                    Value::Dict(dict)
                }
                "enum" => {
                    let class = &registry.enums[items[0].as_str().expect("class")];
                    class.member(items[1].as_str().expect("member"))
                }
                "path" => {
                    let concrete = items[0].as_str().expect("class") != "PurePosixPath";
                    PathObject::new(items[1].as_str().expect("path"), concrete).value()
                }
                "uuid" => UuidObject(
                    eos_pydantic::uuid::Uuid::parse_str(items[0].as_str().expect("uuid"))
                        .expect("a UUID"),
                )
                .value(),
                "model" => {
                    let class = registry.model(items[0].as_str().expect("class"));
                    let dict = items[1]
                        .as_map()
                        .expect("a dict")
                        .iter()
                        .map(|(k, v)| (k.clone(), decode(v, registry)))
                        .collect();
                    let fields_set = items[2]
                        .as_list()
                        .expect("the fields set")
                        .iter()
                        .map(|f| f.as_str().expect("a name").to_owned())
                        .collect();
                    let extra = match &items[3] {
                        Golden::Null => None,
                        Golden::Map(map) => Some(
                            map.iter()
                                .map(|(k, v)| (k.clone(), decode(v, registry)))
                                .collect(),
                        ),
                        other => panic!("extra {other:?}"),
                    };
                    Value::Model(Box::new(ModelInstance {
                        class: Arc::clone(class),
                        dict,
                        fields_set,
                        extra,
                        private: new_private(class),
                    }))
                }
                other => panic!("unknown tag {other}"),
            }
        }
        other => panic!("no pydantic value for {other:?}"),
    }
}

/// Returns the pairs of an encoded dict of string keys.
pub fn decode_pairs(golden: &Golden, registry: &Registry) -> Vec<(String, Value)> {
    match decode(golden, registry) {
        Value::Dict(dict) => dict
            .into_pairs()
            .into_iter()
            .map(|(k, v)| (k.as_str_like().expect("a str key").to_owned(), v))
            .collect(),
        other => panic!("not a dict: {}", other.repr()),
    }
}

// --------------------------------------------------------------------------------------
// Encoding
// --------------------------------------------------------------------------------------

const RESERVED_KEYS: [&str; 5] = ["$f64", "$np", "$nd", "$bytes", "$shared"];

fn tagged(tag: &str, items: impl IntoIterator<Item = Golden>) -> Golden {
    let mut list = vec![Golden::Str(tag.to_owned())];
    list.extend(items);
    Golden::List(list)
}

fn str_map(pairs: &[(String, Value)]) -> Golden {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.clone(), encode(value));
    }
    Golden::Map(map)
}

/// Returns a value in its golden form.
pub fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(int)) => Golden::Int(*int),
        Value::Int(int) => tagged("int", [Golden::Str(int.to_string())]),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::Bytes(bytes) => Golden::Bytes(bytes.clone()),
        Value::List(items) => tagged("list", items.iter().map(encode)),
        Value::Tuple(items) => tagged("tuple", items.iter().map(encode)),
        Value::Set(items) => tagged("set", items.iter().map(encode)),
        Value::FrozenSet(items) => tagged("frozenset", items.iter().map(encode)),
        Value::Dict(dict) => {
            if dict
                .iter()
                .all(|(k, _)| matches!(k, Value::Str(s) if !RESERVED_KEYS.contains(&s.as_str())))
            {
                let mut map = Map::new();
                for (key, item) in dict.iter() {
                    if let Value::Str(key) = key {
                        map.insert(key.clone(), encode(item));
                    }
                }
                Golden::Map(map)
            } else {
                tagged(
                    "dict",
                    dict.iter()
                        .map(|(k, v)| Golden::List(vec![encode(k), encode(v)])),
                )
            }
        }
        Value::Enum(member) => tagged(
            "enum",
            [
                Golden::Str(member.class.name.clone()),
                Golden::Str(member.name().to_owned()),
            ],
        ),
        Value::Model(model) => tagged(
            "model",
            [
                Golden::Str(model.class.name.clone()),
                str_map(&model.dict),
                Golden::List(
                    model
                        .fields_set_sorted()
                        .into_iter()
                        .map(Golden::Str)
                        .collect(),
                ),
                model
                    .extra
                    .as_ref()
                    .map_or(Golden::Null, |extra| str_map(extra)),
            ],
        ),
        Value::Exception(error) => tagged(
            "exception",
            [
                Golden::Str(error.class.clone()),
                Golden::Str(error.message.clone()),
            ],
        ),
        Value::Ext(ext) => {
            if let Some(path) = ext.0.as_any().downcast_ref::<PathObject>() {
                tagged(
                    "path",
                    [
                        Golden::Str(ext.0.type_name().to_owned()),
                        Golden::Str(path.text.clone()),
                    ],
                )
            } else if ext.0.as_any().is::<UuidObject>() {
                tagged("uuid", [Golden::Str(ext.0.str())])
            } else {
                panic!("no golden form for an object of {}", ext.0.class_repr())
            }
        }
    }
}

/// `error_outcome`: what a caller sees of a `ValidationError`; `json` is
/// `{"raised": [class, message]}` where `json()` raises (a `ValueError`).
pub fn error_outcome(error: &ValidationError) -> Golden {
    Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", encode(&error.errors())),
        ("str", Golden::Str(error.to_string())),
        ("json", attempt(error.json().map(Golden::Str))),
    ])
}

/// `attempt`: `{"ok": value}` or `{"raised": [class, message]}`.
pub fn attempt<E: eos_numeric::PyException>(result: Result<Golden, E>) -> Golden {
    match result {
        Ok(value) => Golden::map([("ok", value)]),
        Err(error) => Golden::map([(
            "raised",
            Golden::List(vec![
                Golden::Str(error.class_name().to_owned()),
                Golden::Str(error.to_string()),
            ]),
        )]),
    }
}

/// `attempt` of a function that raises a Python exception of any class.
pub fn attempt_py(result: Result<Golden, eos_pydantic::value::PyErrorValue>) -> Golden {
    match result {
        Ok(value) => Golden::map([("ok", value)]),
        Err(error) => Golden::map([(
            "raised",
            Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
        )]),
    }
}

/// `instance_outcome`: the repr, fields set, value, private attributes (unless the registry
/// leaves them out) and the three dumps of a model, each observed on its own.
pub fn instance_outcome(instance: &Value, registry: &Registry) -> Golden {
    let Value::Model(model) = instance else {
        panic!("not a model: {}", instance.repr());
    };
    let options = DumpOptions::default();
    let mut pairs = vec![
        ("repr", attempt_py(instance.try_repr().map(Golden::Str))),
        (
            "fields_set",
            Golden::List(
                model
                    .fields_set_sorted()
                    .into_iter()
                    .map(Golden::Str)
                    .collect(),
            ),
        ),
        ("value", encode(instance)),
        (
            "dump",
            attempt(serialize::model_dump(instance, &options).map(|v| encode(&v))),
        ),
        (
            "dump_json_mode",
            attempt(serialize::model_dump_json_mode(instance, &options).map(|v| encode(&v))),
        ),
        (
            "dump_json",
            attempt(serialize::model_dump_json(instance, &options, None).map(Golden::Str)),
        ),
    ];
    if !registry.omit_private {
        let private = match &model.private {
            None => Golden::Null,
            Some(pairs) => encode(&Value::Dict(Dict::from_str_pairs(pairs.clone()))),
        };
        pairs.push(("private", private));
    }
    Golden::map(pairs)
}

/// Compares the outcome of a validation: `{"ok": ...}`, `{"error": ...}` or a raise.
pub fn compare_validation(
    call: &Call,
    result: Result<Value, ModelError>,
    registry: &Registry,
) -> Result<(), eos_parity::Mismatch> {
    match result {
        Ok(instance) => {
            call.compare_result(Golden::map([("ok", instance_outcome(&instance, registry))]))
        }
        Err(ModelError::Validation(error)) => {
            call.compare_result(Golden::map([("error", error_outcome(&error))]))
        }
        Err(ModelError::Raised(error)) => call.compare_raised(&raised(&error)),
    }
}

/// `model_post_init` of a decoded instance: the private attributes from their factories.
fn new_private(class: &ModelClass) -> Option<Vec<(String, Value)>> {
    if class.private.is_empty() {
        return None;
    }
    Some(
        class
            .private
            .iter()
            .map(|(name, factory)| {
                (
                    name.clone(),
                    factory().expect("the private factories do not raise"),
                )
            })
            .collect(),
    )
}

/// The classes of `devices/heatpump.py`, with `__pydantic_private__` left out of the
/// outcomes (its `_uuid` is random).
pub fn registry() -> &'static Registry {
    static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry {
            omit_private: true,
            ..Registry::default()
        };
        registry.add(&eos_heatpump::heatpump::classes::all());
        registry
    })
}

/// A recorded value decoded with the heat-pump classes.
pub fn value(golden: &Golden) -> Value {
    decode(golden, registry())
}

/// The outcome of a function of the reference as a recorded raise compares it.
pub fn compare_outcome<T>(
    call: &Call,
    result: Result<T, eos_heatpump::error::Error>,
    golden: impl FnOnce(T) -> Golden,
) -> Result<(), eos_parity::Mismatch> {
    match result {
        Ok(value) => call.compare_result(golden(value)),
        Err(error) => call.compare_raised(&error),
    }
}

// --------------------------------------------------------------------------------------
// The arguments and outcomes of the function cases
// --------------------------------------------------------------------------------------

/// The typed struct of an encoded model argument.
pub fn model<T: eos_heatpump::heatpump::FromInstance>(
    call: &Call,
    name: &str,
) -> Result<T, eos_parity::Error> {
    Ok(T::from_instance(&value(call.arg(name)?)).expect("a readable instance"))
}

/// The typed struct of an encoded model argument that may be `None`.
pub fn optional_model<T: eos_heatpump::heatpump::FromInstance>(
    call: &Call,
    name: &str,
) -> Result<Option<T>, eos_parity::Error> {
    match call.arg(name)? {
        Golden::Null => Ok(None),
        golden => Ok(Some(
            T::from_instance(&value(golden)).expect("a readable instance"),
        )),
    }
}

/// A float argument: a float, or an int the reference turns into one with `float()`.
pub fn number(golden: &Golden) -> Result<f64, eos_parity::Error> {
    match golden {
        #[allow(clippy::cast_precision_loss)]
        Golden::Int(int) => Ok(*int as f64),
        other => other.as_f64(),
    }
}

/// A float argument that may be `None`.
pub fn optional_number(golden: &Golden) -> Result<Option<f64>, eos_parity::Error> {
    match golden {
        Golden::Null => Ok(None),
        other => number(other).map(Some),
    }
}

/// The floats of a list argument.
pub fn numbers(golden: &Golden) -> Result<Vec<f64>, eos_parity::Error> {
    golden.as_list()?.iter().map(number).collect()
}

/// An attribute of `WeatherDataRecord(...)` given this value: `None`, or pydantic's float of
/// a float, an int, a bool or a numeric string.
pub fn weather_value(golden: &Golden) -> Result<Option<f64>, eos_parity::Error> {
    Ok(match golden {
        Golden::Null => None,
        Golden::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Golden::Str(text) => Some(text.trim().parse().expect("a float text")),
        other => Some(number(other)?),
    })
}

/// `_fields` of a result model: its field values in their order.
pub fn fields<T: eos_heatpump::heatpump::FromInstance>(value: &T) -> Golden {
    encode(&Value::List(
        value.fields().into_iter().map(|(_, v)| v).collect(),
    ))
}

/// `["raised", class, message]` of a sweep.
pub fn sweep_raised(error: &eos_heatpump::error::Error) -> Golden {
    Golden::List(vec![
        Golden::Str("raised".to_owned()),
        Golden::Str(eos_numeric::PyException::class_name(error).to_owned()),
        Golden::Str(error.to_string()),
    ])
}
