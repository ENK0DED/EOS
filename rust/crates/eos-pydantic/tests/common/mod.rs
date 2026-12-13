//! The golden form of pydantic's values and outcomes (`parity/pydanticcodec.py`), and the
//! replay of the recorded functions of the targets `parity/targets/pydantic*.py`.

#![allow(dead_code)] // each test file uses some of them

pub mod celsius;
pub mod describe;
pub mod samples;

use std::collections::HashMap;
use std::sync::Arc;

use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::errors::{ErrorsOptions, ValidationError};
use eos_pydantic::ext::{PathObject, UuidObject};
use eos_pydantic::model::{self, Error as ModelError, ValidateOptions};
use eos_pydantic::schema::{Extra, ModelClass, SerMode, Type};
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{Dict, EnumClass, Int, ModelInstance, PyErrorValue, Value, py_set};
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

/// A Python exception as a recorded raise compares it: its class and `str()`.
pub fn raised(error: &eos_pydantic::value::PyErrorValue) -> Raised {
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
                "celsius" => {
                    let degrees = decode(&items[0], registry);
                    celsius::CelsiusObject::value(match degrees {
                        Value::Float(float) => float,
                        Value::Int(int) => int.to_f64().expect("degrees"),
                        other => panic!("degrees: {}", other.repr()),
                    })
                }
                "stamp" => celsius::StampObject::value(),
                "left" => celsius::LeftObject::value(),
                "right" => celsius::RightObject::value(),
                "partial" => celsius::PartialObject::value(),
                "exception" => Value::Exception(PyErrorValue {
                    class: items[0].as_str().expect("class").to_owned(),
                    message: items[1].as_str().expect("message").to_owned(),
                }),
                "samples" => samples::SamplesObject::value(
                    items.iter().map(|item| decode(item, registry)).collect(),
                ),
                "rows" => samples::RowsObject::value(
                    items.iter().map(|item| decode(item, registry)).collect(),
                ),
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
                        private: None,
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
                // The `__slots__` of `RootModel` leave `__pydantic_private__` to `__dict__`.
                match (&model.private, model.class.root) {
                    (Some(private), true) => {
                        let mut dict = model.dict.clone();
                        dict.push((
                            "__pydantic_private__".to_owned(),
                            Value::Dict(Dict::from_str_pairs(private.clone())),
                        ));
                        str_map(&dict)
                    }
                    _ => str_map(&model.dict),
                },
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
            } else if let Some(celsius) = ext.0.as_any().downcast_ref::<celsius::CelsiusObject>() {
                tagged("celsius", [encode(&Value::Float(celsius.0))])
            } else if let Some(samples) = ext.0.as_any().downcast_ref::<samples::SamplesObject>() {
                tagged("samples", samples.0.iter().map(encode))
            } else if let Some(rows) = ext.0.as_any().downcast_ref::<samples::RowsObject>() {
                tagged("rows", rows.0.iter().map(encode))
            } else if ext.0.as_any().is::<celsius::StampObject>() {
                tagged("stamp", [])
            } else if ext.0.class_repr() == "<class 'datetime.datetime'>" {
                tagged("datetime", [Golden::Str(ext.0.str())])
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
fn compare_validation(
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

pub fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

/// Replays a case of `validate(model, data, kind)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_validate(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let data = call.arg("data")?;
        // The kind, then keywords of the call: `extra=forbid`, `by_alias=False`.
        let mut words = str_arg(call, "kind")?.split(' ');
        let kind = words.next().unwrap_or_default();
        let mut keywords = ValidateOptions::default();
        for word in words {
            let flag = || match word.split_once('=').map(|(_, text)| text) {
                Some("True") => true,
                Some("False") => false,
                other => panic!("not a bool: {other:?}"),
            };
            match word.split_once('=') {
                Some(("extra", text)) => keywords.extra = Some(extra_of(text)),
                Some(("by_alias", _)) => keywords.by_alias = Some(flag()),
                Some(("by_name", _)) => keywords.by_name = Some(flag()),
                _ => panic!("unknown keyword {word}"),
            }
        }
        let options = |strict: Option<bool>| ValidateOptions { strict, ..keywords };
        let result = match kind {
            "python" => model::model_validate_with(class, &decode(data, registry), options(None)),
            "strict" => {
                model::model_validate_with(class, &decode(data, registry), options(Some(true)))
            }
            "json" => model::model_validate_json_with(class, data.as_str()?, options(None)),
            _ => model::model_validate_json_with(class, data.as_str()?, options(Some(true))),
        };
        report.add(compare_validation(call, result, registry));
    }
    report.finish();
    Ok(())
}

fn extra_of(text: &str) -> Extra {
    match text {
        "ignore" => Extra::Ignore,
        "allow" => Extra::Allow,
        "forbid" => Extra::Forbid,
        other => panic!("unknown extra {other}"),
    }
}

/// The instance of `class` validated from the recorded `data`.
pub fn validated(class: &Arc<ModelClass>, data: &Golden, registry: &Registry) -> Value {
    model::model_validate(class, &decode(data, registry), None).expect("valid data")
}

/// Replays a case of `assign(model, data, field, value)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_assign(name: &str, registry: &Registry) -> Result<(), Error> {
    replay_assign_with(name, registry, |instance, field, value| {
        model::setattr(instance, field, value).map(|()| None)
    })
}

/// Replays a case of `assign(model, data, field, value)` with the assignment `entry`
/// (`setattr` or `__pydantic_validator__.validate_assignment`, which also returns what the
/// core entry returned, recorded as `returned`).
///
/// # Errors
///
/// A case that does not load.
pub fn replay_assign_with(
    name: &str,
    registry: &Registry,
    entry: impl Fn(&mut Value, &str, Value) -> Result<Option<Value>, ModelError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let mut instance = validated(class, call.arg("data")?, registry);
        let value = decode(call.arg("value")?, registry);
        let result = entry(&mut instance, str_arg(call, "field")?, value);
        let state = instance_outcome(&instance, registry);
        let outcome = match result {
            Ok(None) => Ok(Golden::map([("ok", Golden::Bool(true)), ("state", state)])),
            Ok(Some(returned)) => Ok(Golden::map([
                ("ok", Golden::Bool(true)),
                ("returned", encode(&returned)),
                ("state", state),
            ])),
            Err(ModelError::Validation(error)) => Ok(Golden::map([
                ("error", error_outcome(&error)),
                ("state", state),
            ])),
            Err(ModelError::Raised(error)) => Err(raised(&error)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// The dump options of a recorded options map over `base`, with `mode == "json"` and the
/// indent. `warnings` changes no result of the port.
///
/// # Errors
///
/// An option of the wrong kind.
pub fn dump_options(
    recorded: &Golden,
    base: DumpOptions,
    registry: &Registry,
) -> Result<(DumpOptions, bool, Option<usize>), Error> {
    let mut options = base;
    let mut json_mode = false;
    let mut indent = None;
    for (key, value) in recorded.as_map()? {
        match key.as_str() {
            "mode" => json_mode = value.as_str()? == "json",
            "indent" => indent = Some(usize::try_from(value.as_i64()?).expect("an indent")),
            "include" => options.include = Some(decode(value, registry)),
            "exclude" => options.exclude = Some(decode(value, registry)),
            "by_alias" => options.by_alias = value.as_bool()?,
            "exclude_unset" => options.exclude_unset = value.as_bool()?,
            "exclude_defaults" => options.exclude_defaults = value.as_bool()?,
            "exclude_none" => options.exclude_none = value.as_bool()?,
            "round_trip" => options.round_trip = value.as_bool()?,
            "exclude_computed_fields" => options.exclude_computed_fields = value.as_bool()?,
            "warnings" => {}
            other => panic!("unknown option {other}"),
        }
    }
    Ok((options, json_mode, indent))
}

/// Replays a case of `aliased_dumps(model, data, options)`: `to_jsonable_python` with the
/// options it takes (its own default `by_alias=True`), of the instance and of
/// `{"k": [instance]}`, and the dumps of a `TypeAdapter` of the model with all options.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_aliased_dumps(name: &str, registry: &Registry) -> Result<(), Error> {
    const JSONABLE: [&str; 5] = [
        "include",
        "exclude",
        "by_alias",
        "exclude_none",
        "round_trip",
    ];
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let instance = validated(class, call.arg("data")?, registry);
        let recorded = call.arg("options")?;
        let (options, _, _) = dump_options(recorded, DumpOptions::default(), registry)?;
        let jsonable_only = Golden::map(
            recorded
                .as_map()?
                .iter()
                .filter(|(key, _)| JSONABLE.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        let jsonable_base = DumpOptions {
            by_alias: true,
            ..DumpOptions::default()
        };
        let (jsonable_options, _, _) = dump_options(&jsonable_only, jsonable_base, registry)?;
        let jsonable = |value: &Value| {
            attempt(
                if jsonable_only.as_map().is_ok_and(|map| map.is_empty()) {
                    serialize::to_jsonable_python(value)
                } else {
                    serialize::to_jsonable_python_with(value, &jsonable_options)
                }
                .map(|v| encode(&v)),
            )
        };
        let nested = Value::Dict(Dict::from_str_pairs(vec![(
            "k".to_owned(),
            Value::List(vec![instance.clone()]),
        )]));
        let adapter = TypeAdapter::new(&Type::Model(Arc::clone(class)));
        report.add(
            call.compare_result(Golden::map([
                ("jsonable", jsonable(&instance)),
                ("jsonable_nested", jsonable(&nested)),
                (
                    "python",
                    attempt(
                        adapter
                            .dump_python_with(&instance, SerMode::Python, &options)
                            .map(|v| encode(&v)),
                    ),
                ),
                (
                    "json_mode",
                    attempt(
                        adapter
                            .dump_python_with(&instance, SerMode::Json, &options)
                            .map(|v| encode(&v)),
                    ),
                ),
                (
                    "json",
                    attempt(
                        adapter
                            .dump_json_with(&instance, None, &options)
                            .map(Golden::Str),
                    ),
                ),
            ])),
        );
    }
    report.finish();
    Ok(())
}

/// Replays a case of `dump(model, data, options)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_dump(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let instance = validated(class, call.arg("data")?, registry);
        let (options, json_mode, indent) =
            dump_options(call.arg("options")?, DumpOptions::default(), registry)?;
        let python = if json_mode {
            serialize::model_dump_json_mode(&instance, &options)
        } else {
            serialize::model_dump(&instance, &options)
        };
        let json = serialize::model_dump_json(&instance, &options, indent);
        report.add(call.compare_result(Golden::map([
            ("python", attempt(python.map(|v| encode(&v)))),
            ("json", attempt(json.map(Golden::Str))),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `error_entries(model, data, options)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_error_entries(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let mut options = ErrorsOptions::default();
        for (key, value) in call.arg("options")?.as_map()? {
            match key.as_str() {
                "include_url" => options.include_url = value.as_bool()?,
                "include_context" => options.include_context = value.as_bool()?,
                "include_input" => options.include_input = value.as_bool()?,
                other => panic!("unknown option {other}"),
            }
        }
        let outcome = match model::model_validate(class, &decode(call.arg("data")?, registry), None)
        {
            Ok(_) => Golden::map([("ok", Golden::Bool(true))]),
            Err(ModelError::Validation(error)) => {
                Golden::map([("errors", encode(&error.errors_with(options)))])
            }
            Err(ModelError::Raised(error)) => panic!("raised {}", error.message),
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `adapt(annotation, data, kind)` with the adapters by name.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_adapt(
    name: &str,
    registry: &Registry,
    adapters: &HashMap<&str, TypeAdapter>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let adapter = &adapters[str_arg(call, "annotation")?];
        let data = call.arg("data")?;
        let result = match str_arg(call, "kind")? {
            "json" => adapter.validate_json(data.as_str()?, ValidateOptions::default()),
            kind => adapter.validate_python(
                &decode(data, registry),
                ValidateOptions {
                    strict: (kind == "strict").then_some(true),
                    ..ValidateOptions::default()
                },
            ),
        };
        report.add(match result {
            Ok(value) => call.compare_result(Golden::map([("ok", encode(&value))])),
            Err(ModelError::Validation(error)) => {
                call.compare_result(Golden::map([("error", error_outcome(&error))]))
            }
            Err(ModelError::Raised(error)) => call.compare_raised(&raised(&error)),
        });
    }
    report.finish();
    Ok(())
}

/// Replays a case of `jsonable(model, data)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_jsonable(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let data = call.arg("data")?;
        let value = match call.arg("model")? {
            Golden::Null => decode(data, registry),
            model => validated(registry.model(model.as_str()?), data, registry),
        };
        report.add(call.compare_result(attempt(
            serialize::to_jsonable_python(&value).map(|v| encode(&v)),
        )));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `construct(model, values)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_construct(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        match model::model_construct(class, decode_pairs(call.arg("values")?, registry)) {
            Ok(instance) => report.add(call.compare_result(instance_outcome(&instance, registry))),
            Err(error) => report.add(call.compare_raised(&raised(&error))),
        }
    }
    report.finish();
    Ok(())
}

/// Replays a case of `construct_fields_set(model, values, fields_set)`: the outcome of the
/// instance and its `model_dump(exclude_unset=True)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_construct_fields_set(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let fields_set = call
            .arg("fields_set")?
            .as_list()?
            .iter()
            .map(|name| name.as_str().map(str::to_owned))
            .collect::<Result<Vec<String>, Error>>()?;
        match model::model_construct_with_fields_set(
            class,
            decode_pairs(call.arg("values")?, registry),
            Some(fields_set),
        ) {
            Ok(instance) => {
                let Golden::Map(mut outcome) = instance_outcome(&instance, registry) else {
                    panic!("an outcome is a map");
                };
                let unset = serialize::model_dump(
                    &instance,
                    &DumpOptions {
                        exclude_unset: true,
                        ..DumpOptions::default()
                    },
                );
                outcome.insert("dump_unset".to_owned(), attempt(unset.map(|v| encode(&v))));
                report.add(call.compare_result(Golden::Map(outcome)));
            }
            Err(error) => report.add(call.compare_raised(&raised(&error))),
        }
    }
    report.finish();
    Ok(())
}

/// Replays a case of `copy(model, data, update, deep)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_copy(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let instance = validated(class, call.arg("data")?, registry);
        let update = match call.arg("update")? {
            Golden::Null => None,
            other => Some(decode_pairs(other, registry)),
        };
        let copied = model::model_copy(&instance, update, call.arg("deep")?.as_bool()?);
        report.add(call.compare_result(Golden::map([
            ("repr", Golden::Str(copied.repr())),
            ("value", encode(&copied)),
            (
                "equal",
                Golden::Bool(eos_pydantic::value::py_eq(&copied, &instance)),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `equal(model, first, second)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_equal(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let first = validated(class, call.arg("first")?, registry);
        let second = validated(class, call.arg("second")?, registry);
        report.add(call.compare_result(Golden::Bool(eos_pydantic::value::py_eq(&first, &second))));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `equal(model, data, update)`: two validations of `data`, and a copy
/// updated with `update`, each compared with the first.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_equal_copy(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let first = validated(class, call.arg("data")?, registry);
        let second = validated(class, call.arg("data")?, registry);
        let update = match call.arg("update")? {
            Golden::Map(map) => map
                .iter()
                .map(|(key, value)| (key.clone(), decode(value, registry)))
                .collect(),
            _ => Vec::new(),
        };
        let copied = model::model_copy(&first, Some(update), false);
        report.add(call.compare_result(Golden::map([
            (
                "twice",
                Golden::Bool(eos_pydantic::value::py_eq(&first, &second)),
            ),
            (
                "copy",
                Golden::Bool(eos_pydantic::value::py_eq(&copied, &first)),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

// --------------------------------------------------------------------------------------
// The depth limit of the dumps
// --------------------------------------------------------------------------------------

/// `_nest`: `leaf` inside `levels` lists (`container` `list`) or dicts `{"k": ...}`.
fn nest(levels: usize, leaf: Value, container: &str) -> Value {
    let mut value = leaf;
    for _ in 0..levels {
        value = if container == "list" {
            Value::List(vec![value])
        } else {
            Value::Dict(Dict::from_str_pairs(vec![("k".into(), value)]))
        };
    }
    value
}

/// `_runs`: the tokens joined by spaces, a run of more than three as `token*count`.
fn runs(tokens: &[String]) -> String {
    let mut out = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let end = (index..tokens.len())
            .find(|&end| tokens[end] != tokens[index])
            .unwrap_or(tokens.len());
        let count = end - index;
        if count > 3 {
            out.push(format!("{}*{count}", tokens[index]));
        } else {
            out.push(tokens[index..end].join(" "));
        }
        index = end;
    }
    out.join(" ")
}

/// `_squeeze`: every run of more than three of one character as `char*count`.
fn squeeze(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let end = (index..chars.len())
            .find(|&end| chars[end] != chars[index])
            .unwrap_or(chars.len());
        let count = end - index;
        if count > 3 {
            out.push_str(&format!("{}*{count}", chars[index]));
        } else {
            out.extend(&chars[index..end]);
        }
        index = end;
    }
    out
}

/// `_shape`: the nesting of a dump as tokens.
fn shape(value: &Value) -> String {
    fn pairs_tokens(pairs: &[(String, &Value)], tokens: &mut Vec<String>) {
        let key = pairs
            .iter()
            .find(|(_, v)| matches!(v, Value::List(_) | Value::Dict(_) | Value::Model(_)))
            .map(|(k, _)| k.clone());
        let rest: String = pairs
            .iter()
            .filter(|(k, _)| Some(k) != key.as_ref())
            .map(|(k, v)| format!(",{k}={}", v.repr()))
            .collect();
        tokens.push(format!("{{{}{rest}", key.clone().unwrap_or_default()));
        if let Some(key) = key {
            let value = pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
            if let Some(value) = value {
                value_tokens(value, tokens);
            }
        }
    }
    fn value_tokens(value: &Value, tokens: &mut Vec<String>) {
        match value {
            Value::List(items) if items.len() == 1 => {
                tokens.push("[".into());
                value_tokens(&items[0], tokens);
            }
            Value::Model(model) => {
                tokens.push(format!("<{}>", model.class.name));
                let pairs: Vec<(String, &Value)> =
                    model.dict.iter().map(|(k, v)| (k.clone(), v)).collect();
                pairs_tokens(&pairs, tokens);
            }
            Value::Dict(dict) => {
                let pairs: Vec<(String, &Value)> = dict
                    .iter()
                    .map(|(k, v)| (k.as_str_like().expect("a str key").to_owned(), v))
                    .collect();
                pairs_tokens(&pairs, tokens);
            }
            other => tokens.push(other.repr()),
        }
    }
    let mut tokens = Vec::new();
    value_tokens(value, &mut tokens);
    runs(&tokens)
}

/// Replays a case of `nested_dump(model, field, levels, leaf, container, mode)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_nested_dump(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let levels = usize::try_from(call.arg("levels")?.as_i64()?).expect("a count");
        let value = nest(
            levels,
            decode(call.arg("leaf")?, registry),
            str_arg(call, "container")?,
        );
        let field = str_arg(call, "field")?;
        let data = if field == "i.a" {
            let inner = Value::Dict(Dict::from_str_pairs(vec![("a".into(), value)]));
            Value::Dict(Dict::from_str_pairs(vec![("i".into(), inner)]))
        } else {
            Value::Dict(Dict::from_str_pairs(vec![(field.to_owned(), value)]))
        };
        let instance = model::model_validate(class, &data, None).expect("valid data");
        let options = DumpOptions::default();
        let mode = str_arg(call, "mode")?;
        let outcome = (|| -> Result<Golden, SerializationError> {
            Ok(Golden::Str(match mode {
                "serde" => squeeze(&serialize::model_dump_json(&instance, &options, None)?),
                "json" => shape(&serialize::model_dump_json_mode(&instance, &options)?),
                _ => shape(&serialize::model_dump(&instance, &options)?),
            }))
        })();
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// `_nest_kinds(levels, leaf, kind)` of the recorder: `leaf` inside `levels` lists, tuples,
/// dicts `{"k": ...}` or frozensets, or (`mix`) a list, a tuple and a dict in turn.
fn nest_kinds(levels: usize, leaf: Value, kind: &str) -> Value {
    let mut value = leaf;
    for level in 0..levels {
        let each = if kind == "mix" {
            ["list", "tuple", "dict"][level % 3]
        } else {
            kind
        };
        value = match each {
            "list" => Value::List(vec![value]),
            "tuple" => Value::Tuple(vec![value]),
            "dict" => Value::Dict(Dict::from_str_pairs(vec![("k".to_owned(), value)])),
            _ => Value::FrozenSet(vec![value]),
        };
    }
    value
}

/// Replays a case of `deep_value(op, levels, kind, leaf, other)`: `try_repr`, `try_str` or
/// `try_py_eq` of values nested `levels` deep, on the thread of the test (2 MiB of stack).
///
/// # Errors
///
/// A case that does not load.
pub fn replay_deep_value(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let op = str_arg(call, "op")?;
        let levels = call.arg("levels")?.as_usize()?;
        let kind = str_arg(call, "kind")?;
        let first = nest_kinds(levels, decode(call.arg("leaf")?, registry), kind);
        let text = |text: String| {
            let chars: Vec<char> = text.chars().collect();
            Golden::map([
                (
                    "length",
                    Golden::Int(i64::try_from(chars.len()).expect("length")),
                ),
                ("head", Golden::Str(chars[..30].iter().collect())),
                (
                    "tail",
                    Golden::Str(chars[chars.len() - 30..].iter().collect()),
                ),
            ])
        };
        let outcome = match op {
            "repr" => first.try_repr().map(text),
            "str" => first.try_str().map(text),
            "<" => {
                let second = nest_kinds(levels, decode(call.arg("other")?, registry), kind);
                eos_pydantic::value::try_py_compare(
                    &first,
                    &second,
                    eos_pydantic::value::CompareOp::Lt,
                )
                .map(Golden::Bool)
            }
            _ => {
                let second = nest_kinds(levels, decode(call.arg("other")?, registry), kind);
                eos_pydantic::value::try_py_eq(&first, &second).map(Golden::Bool)
            }
        };
        if op == "==" && kind == "frozenset" && levels >= 9999 && has_exception_leaf(&first) {
            // The documented limit: Python finds no equal item by the identity hashes of the
            // two exceptions and returns False; the port compares down to the leaves.
            let error = outcome.expect_err("the comparison raises");
            assert_eq!(
                (error.class.as_str(), error.message.as_str()),
                (
                    "RecursionError",
                    "maximum recursion depth exceeded in comparison"
                ),
                "{}",
                call.label
            );
            call.skip("frozensets around distinct exceptions are a documented limit");
            continue;
        }
        report.add(call.compare_outcome(outcome.map_err(|error| raised(&error))));
    }
    report.finish();
    Ok(())
}

/// Checks the `_at_depth` variants against the calls of a case of `deep_value(...)`: `repr`,
/// `str`, `==` and `<` of values nested `open` levels less, with `open` levels already
/// open, end as the calls at the count 0 do (the same `RecursionError`, or the same bool,
/// or a text). Lists, tuples, dicts and their mix count one level each; frozensets count
/// two and are left out.
///
/// # Errors
///
/// A case that does not load.
///
/// # Panics
///
/// Where an outcome differs.
pub fn check_deep_value_at_depth(
    name: &str,
    registry: &Registry,
    open: usize,
) -> Result<(), Error> {
    use eos_pydantic::value::{CompareOp, try_py_compare_at_depth, try_py_eq_at_depth};
    let mut checked = 0;
    for call in &Case::load(name)?.calls {
        let op = str_arg(call, "op")?;
        let levels = call.arg("levels")?.as_usize()?;
        let kind = str_arg(call, "kind")?;
        if kind == "frozenset" || levels < open {
            continue;
        }
        let at = |levels: usize, depth: usize| -> Result<Option<bool>, PyErrorValue> {
            let first = nest_kinds(
                levels,
                decode(call.arg("leaf").expect("leaf"), registry),
                kind,
            );
            let second = || {
                nest_kinds(
                    levels,
                    decode(call.arg("other").expect("other"), registry),
                    kind,
                )
            };
            match op {
                "repr" => first.try_repr_at_depth(depth).map(|_| None),
                "str" => first.try_str_at_depth(depth).map(|_| None),
                "<" => try_py_compare_at_depth(&first, &second(), CompareOp::Lt, depth).map(Some),
                _ => try_py_eq_at_depth(&first, &second(), depth).map(Some),
            }
        };
        assert_eq!(at(levels - open, open), at(levels, 0), "{}", call.label);
        checked += 1;
    }
    assert!(checked > 0, "no call of {name} checked");
    Ok(())
}

/// Returns whether the innermost value of one-item containers is an exception.
fn has_exception_leaf(value: &Value) -> bool {
    let mut value = value;
    loop {
        value = match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::FrozenSet(items)
            | Value::Set(items) => &items[0],
            Value::Dict(dict) => dict.iter().next().expect("one item").1,
            Value::Exception(_) => return true,
            _ => return false,
        };
    }
}

/// Replays a case of `deep_error(levels)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_deep_error(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let levels = usize::try_from(call.arg("levels")?.as_i64()?).expect("a count");
        let data = Value::Dict(Dict::from_str_pairs(vec![(
            "x".into(),
            nest(levels, Value::from(0), "list"),
        )]));
        let Err(ModelError::Validation(error)) =
            model::model_validate(registry.model("IntField"), &data, None)
        else {
            panic!("IntField took a list");
        };
        let outcome = error.json().map(|json| {
            Golden::map([
                ("json", Golden::Str(squeeze(&json))),
                ("str", Golden::Str(squeeze(&error.to_string()))),
            ])
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
