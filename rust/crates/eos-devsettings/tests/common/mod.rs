//! The golden form of pydantic's values and outcomes (`parity/pydanticcodec.py`,
//! `parity/devsettingscodec.py`), and the replay of the recorded functions of the targets
//! `parity/targets/devsettings*.py`. Taken from the tests of `eos-pydantic`, with the fields
//! that wait for other packages left out of the outcomes and the field descriptions.

#![allow(dead_code)] // each test file uses some of them

pub mod golden;

use std::collections::HashMap;
use std::sync::Arc;

use eos_devsettings::numpyprint::NdArrayObject;
use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::errors::ValidationError;
use eos_pydantic::ext::{PathObject, UuidObject};
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{Dict, EnumClass, Int, ModelInstance, Value, py_set};
use num_bigint::BigInt;

/// The classes a case names.
#[derive(Default)]
pub struct Registry {
    /// The model classes by name.
    pub models: HashMap<String, Arc<ModelClass>>,
    /// The enum classes by name.
    pub enums: HashMap<String, Arc<EnumClass>>,
    /// Per model, the fields the declaration leaves out (they wait for another package).
    pub waiting: HashMap<String, Vec<&'static str>>,
}

impl Registry {
    /// Adds model classes.
    pub fn add(&mut self, classes: &[&Arc<ModelClass>]) {
        for class in classes {
            self.models.insert(class.name.clone(), Arc::clone(class));
        }
    }

    /// Adds a model class with the fields its declaration leaves out.
    pub fn add_waiting(&mut self, class: &Arc<ModelClass>, waiting: &[&'static str]) {
        self.add(&[class]);
        self.waiting.insert(class.name.clone(), waiting.to_vec());
    }

    /// Adds enum classes.
    pub fn add_enums(&mut self, classes: &[&Arc<EnumClass>]) {
        for class in classes {
            self.enums.insert(class.name.clone(), Arc::clone(class));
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

fn raised(error: &eos_pydantic::value::PyErrorValue) -> Raised {
    let class = match error.class.as_str() {
        "ValueError" => "ValueError",
        "TypeError" => "TypeError",
        "AttributeError" => "AttributeError",
        "AssertionError" => "AssertionError",
        "OverflowError" => "OverflowError",
        "RuntimeError" => "RuntimeError",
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
                "ndarray" => NdArrayObject::value(
                    items
                        .iter()
                        .map(|item| match decode(item, registry) {
                            Value::Float(x) => x,
                            other => panic!("no float: {}", other.repr()),
                        })
                        .collect(),
                ),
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
            } else if let Some(array) = ext.0.as_any().downcast_ref::<NdArrayObject>() {
                tagged("ndarray", array.0.iter().map(|x| encode(&Value::Float(*x))))
            } else {
                tagged("uuid", [Golden::Str(ext.0.str())])
            }
        }
    }
}

/// `error_outcome`: what a caller sees of a `ValidationError`, `json` as
/// `{"ok": text}` or `{"raised": [class, message]}` where `json()` raises (a `ValueError`).
#[must_use]
pub fn error_outcome(error: &ValidationError) -> Golden {
    let json = match error.json() {
        Ok(text) => Golden::map([("ok", Golden::Str(text))]),
        Err(raised) => Golden::map([(
            "raised",
            Golden::List(vec![
                Golden::Str("ValueError".into()),
                Golden::Str(raised.message),
            ]),
        )]),
    };
    Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", encode(&error.errors())),
        ("str", Golden::Str(error.to_string())),
        ("json", json),
    ])
}

/// `error_outcome_without_input` of `parity/devsettingscodec.py`: the errors without their
/// inputs, without the texts.
#[must_use]
pub fn error_outcome_without_input(error: &ValidationError) -> Golden {
    let errors = match encode(&error.errors()) {
        Golden::List(lines) => Golden::List(
            lines
                .into_iter()
                .map(|line| match line {
                    Golden::Map(map) => Golden::Map(
                        map.iter()
                            .filter(|(key, _)| key.as_str() != "input")
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect(),
                    ),
                    other => other,
                })
                .collect(),
        ),
        other => other,
    };
    Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", errors),
    ])
}

/// `instance_outcome`: the repr, fields set, value and dumps of a model.
///
/// # Errors
///
/// The `PydanticSerializationError` of `model_dump_json`.
pub fn instance_outcome(
    instance: &Value,
    registry: &Registry,
) -> Result<Golden, SerializationError> {
    let Value::Model(model) = instance else {
        panic!("not a model: {}", instance.repr());
    };
    let options = DumpOptions::default();
    let dump_json = serialize::model_dump_json(instance, &options, None)?;
    let dump = serialize::model_dump(instance, &options)?;
    let waiting = registry
        .waiting
        .get(&model.class.name)
        .is_some_and(|names| !names.is_empty());
    Ok(Golden::map([
        (
            "repr",
            if waiting {
                Golden::Null
            } else {
                Golden::Str(instance.repr())
            },
        ),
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
        ("dump", encode(&dump)),
        ("dump_json", Golden::Str(dump_json)),
    ]))
}

/// Compares the outcome of a validation: `{"ok": ...}`, `{"error": ...}` or a raise.
fn compare_validation(
    call: &Call,
    result: Result<Value, ModelError>,
    registry: &Registry,
) -> Result<(), eos_parity::Mismatch> {
    match result {
        Ok(instance) => match instance_outcome(&instance, registry) {
            Ok(outcome) => call.compare_result(Golden::map([("ok", outcome)])),
            Err(error) => call.compare_raised(&error),
        },
        Err(ModelError::Validation(error)) => {
            call.compare_result(Golden::map([("error", error_outcome(&error))]))
        }
        Err(ModelError::Raised(error)) => call.compare_raised(&raised(&error)),
    }
}

/// The outcome of a validation as `validate` records it, `{"ok": ...}` or `{"error": ...}`,
/// or the exception it raises.
pub fn validation_outcome(
    result: Result<Value, ModelError>,
    registry: &Registry,
) -> Result<Golden, Raised> {
    let raise = |class: &'static str, message: String| Raised { class, message };
    match result {
        Ok(instance) => instance_outcome(&instance, registry)
            .map(|outcome| Golden::map([("ok", outcome)]))
            .map_err(|error| raise(error.class, error.message)),
        Err(ModelError::Validation(error)) => Ok(Golden::map([("error", error_outcome(&error))])),
        Err(ModelError::Raised(error)) => Err(raised(&error)),
    }
}

fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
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
        let result = match str_arg(call, "kind")? {
            "python" => model::model_validate(class, &decode(data, registry), None),
            "strict" => model::model_validate(class, &decode(data, registry), Some(true)),
            "json" => model::model_validate_json(class, data.as_str()?, None),
            _ => model::model_validate_json(class, data.as_str()?, Some(true)),
        };
        report.add(compare_validation(call, result, registry));
    }
    report.finish();
    Ok(())
}

fn validated(class: &Arc<ModelClass>, data: &Golden, registry: &Registry) -> Value {
    model::model_validate(class, &decode(data, registry), None).expect("valid data")
}

/// Replays a case of `assign(model, data, field, value)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_assign(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let mut instance = validated(class, call.arg("data")?, registry);
        let value = decode(call.arg("value")?, registry);
        let result =
            model::setattr(&mut instance, str_arg(call, "field")?, value).map(|()| instance);
        let waiting = registry
            .waiting
            .get(&class.name)
            .is_some_and(|names| !names.is_empty());
        match result {
            Err(ModelError::Validation(error)) if waiting => report.add(call.compare_result(
                Golden::map([("error", error_outcome_without_input(&error))]),
            )),
            result => report.add(compare_validation(call, result, registry)),
        }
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
        let mut options = DumpOptions::default();
        let mut json_mode = false;
        let mut indent = None;
        for (key, value) in call.arg("options")?.as_map()? {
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
                other => panic!("unknown option {other}"),
            }
        }
        let outcome = (|| -> Result<Golden, SerializationError> {
            let python = if json_mode {
                serialize::model_dump_json_mode(&instance, &options)?
            } else {
                serialize::model_dump(&instance, &options)?
            };
            let json = serialize::model_dump_json(&instance, &options, indent)?;
            Ok(Golden::map([
                ("python", encode(&python)),
                ("json", Golden::Str(json)),
            ]))
        })();
        report.add(call.compare_outcome(outcome));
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
        let outcome = model::model_construct(class, decode_pairs(call.arg("values")?, registry))
            .map(|instance| {
                Golden::map([
                    ("repr", Golden::Str(instance.repr())),
                    ("value", encode(&instance)),
                ])
            })
            .map_err(|error| raised(&error));
        report.add(call.compare_outcome(outcome));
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

// --------------------------------------------------------------------------------------
// The field descriptions
// --------------------------------------------------------------------------------------

/// What `describe` records for the default factory that draws a random device id.
const RANDOM_DEVICE_ID: &str = "<random device id>";

fn optional_str(text: Option<&String>) -> Golden {
    text.map_or(Golden::Null, |text| Golden::Str(text.clone()))
}

fn optional_value(value: Option<&Value>) -> Golden {
    value.map_or(Golden::Null, encode)
}

/// What `describe` of `parity/devsettingscodec.py` records, from a declaration and the
/// names of the fields it leaves out.
pub fn description(class: &ModelClass, waiting: &[&str]) -> Golden {
    use eos_pydantic::schema::{Config, Default, Extra};
    let fields = class
        .fields
        .iter()
        .map(|field| {
            let info = &field.field;
            let (required, default, factory) = match &info.default {
                Default::Required => (true, Golden::Null, Golden::Null),
                Default::Value(value) => (false, encode(value), Golden::Null),
                Default::Factory(_, name) if name == "device_default_id" => {
                    (false, Golden::Null, Golden::Str(RANDOM_DEVICE_ID.into()))
                }
                Default::Factory(func, _) => (
                    false,
                    Golden::Null,
                    encode(&func().expect("a default factory that does not raise")),
                ),
            };
            Golden::map([
                ("name", Golden::Str(field.name.clone())),
                ("required", Golden::Bool(required)),
                ("default", default),
                ("factory", factory),
                ("alias", optional_str(info.alias.as_ref())),
                (
                    "validation_alias",
                    Golden::List(
                        info.validation_alias
                            .iter()
                            .cloned()
                            .map(Golden::Str)
                            .collect(),
                    ),
                ),
                (
                    "serialization_alias",
                    optional_str(info.serialization_alias.as_ref()),
                ),
                ("title", optional_str(info.title.as_ref())),
                ("description", optional_str(info.description.as_ref())),
                ("examples", optional_value(info.examples.as_ref())),
                ("deprecated", optional_str(info.deprecated.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(info.json_schema_extra.as_ref()),
                ),
                ("exclude", Golden::Bool(info.exclude)),
                ("frozen", Golden::Bool(info.frozen)),
                ("repr", Golden::Bool(info.repr)),
            ])
        })
        .collect();
    let computed = class
        .computed
        .iter()
        .map(|computed| {
            Golden::map([
                ("name", Golden::Str(computed.name.clone())),
                ("description", optional_str(computed.description.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(computed.json_schema_extra.as_ref()),
                ),
                ("repr", Golden::Bool(computed.repr)),
            ])
        })
        .collect();
    let defaults = Config::default();
    let config = &class.config;
    let mut entries: Vec<(&str, Golden)> = Vec::new();
    if config.extra != defaults.extra {
        let extra = match config.extra {
            Extra::Forbid => "forbid",
            Extra::Allow => "allow",
            Extra::Ignore => "ignore",
        };
        entries.push(("extra", Golden::Str(extra.into())));
    }
    for (key, value, default) in [
        ("frozen", config.frozen, defaults.frozen),
        (
            "validate_assignment",
            config.validate_assignment,
            defaults.validate_assignment,
        ),
        (
            "populate_by_name",
            config.populate_by_name,
            defaults.populate_by_name,
        ),
        (
            "use_enum_values",
            config.use_enum_values,
            defaults.use_enum_values,
        ),
        (
            "arbitrary_types_allowed",
            config.arbitrary_types_allowed,
            defaults.arbitrary_types_allowed,
        ),
        (
            "allow_inf_nan",
            config.allow_inf_nan,
            defaults.allow_inf_nan,
        ),
        ("strict", config.strict, defaults.strict),
        (
            "validate_default",
            config.validate_default,
            defaults.validate_default,
        ),
    ] {
        if value != default {
            entries.push((key, Golden::Bool(value)));
        }
    }
    Golden::map([
        ("fields", Golden::List(fields)),
        (
            "waiting",
            Golden::List(
                waiting
                    .iter()
                    .map(|name| Golden::Str((*name).into()))
                    .collect(),
            ),
        ),
        ("computed", Golden::List(computed)),
        ("config", Golden::map(entries)),
    ])
}

/// Replays a case of `describe(model)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_describe(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let model = str_arg(call, "model")?;
        let waiting = registry.waiting.get(model).cloned().unwrap_or_default();
        report.add(call.compare_result(description(registry.model(model), &waiting)));
    }
    report.finish();
    Ok(())
}
