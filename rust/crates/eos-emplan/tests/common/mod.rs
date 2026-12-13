//! The replay of the functions of `parity/emplanmodels.py`: `validate`, `dump`, `describe`,
//! `enum_members` and the method calls, on the classes of `eos_emplan::emplan`.
//!
//! Values cross in the form of `parity/pydantictimecodec.py`; its decoder and encoder are
//! those of `eos-pydantic-time/tests/common` (module [`pt`]), shared, not copied.

#![allow(dead_code)] // each test file uses some of them

#[path = "../../../eos-pydantic-time/tests/common/mod.rs"]
pub mod pt;

use std::sync::{Arc, OnceLock};

use eos_coremodel::hint;
use eos_coremodel::pydantic::{self as coremodel, DumpArgs};
use eos_emplan::emplan::{enums, instruction};
use eos_parity::{Call, Case, Error, Map, Mismatch, Report, Value as Golden, compare_identical};
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{Config, Default, Extra, ModelClass};
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{Dict, EnumClass, Value, py_set};
use eos_pydantic_time::objects;
use eos_pydantic_time::serialize as pt_serialize;
use eos_time::context::with_context;
use eos_time::duration::DurClass;

pub use pt::{NoRustForm, encode};

/// `pt::decode`, with the `pendulum_dt.Duration` values of a model instance marked as
/// the values of their field: in Python the instance holds what the field validator
/// returned, whose JSON text is `to_iso8601_string()` (`PT0.500S`, not `PT0.5S`).
///
/// A `frozenset` (an input of `accept_resource_id`), which `pt::decode` has no form of, is
/// decoded here, with the containers that hold it.
pub fn decode(golden: &Golden, registry: &pt::Registry) -> Result<Value, NoRustForm> {
    if !holds_frozenset(golden) {
        return pt::decode(golden, registry).map(mark_field_durations);
    }
    let all = |items: &[Golden]| {
        items
            .iter()
            .map(|item| decode(item, registry))
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(match golden {
        Golden::Map(map) => {
            let mut dict = Dict::new();
            for (key, item) in map.iter() {
                dict.insert(Value::from(key.as_str()), decode(item, registry)?);
            }
            Value::Dict(dict)
        }
        Golden::List(items) => match items.split_first() {
            Some((Golden::Str(tag), items)) => match tag.as_str() {
                "frozenset" => Value::FrozenSet(py_set(all(items)?)),
                "set" => Value::Set(py_set(all(items)?)),
                "list" => Value::List(all(items)?),
                "tuple" => Value::Tuple(all(items)?),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in items {
                        let pair = all(pair.as_list().expect("a key and a value"))?;
                        let [key, item]: [Value; 2] = pair.try_into().expect("a key and a value");
                        dict.insert(key, item);
                    }
                    Value::Dict(dict)
                }
                _ => return pt::decode(golden, registry).map(mark_field_durations),
            },
            _ => return pt::decode(golden, registry).map(mark_field_durations),
        },
        _ => return pt::decode(golden, registry).map(mark_field_durations),
    })
}

/// Whether a `frozenset` is in `golden`.
fn holds_frozenset(golden: &Golden) -> bool {
    match golden {
        Golden::List(items) => {
            matches!(items.first(), Some(Golden::Str(tag)) if tag == "frozenset")
                || items.iter().any(holds_frozenset)
        }
        Golden::Map(map) => map.iter().any(|(_, item)| holds_frozenset(item)),
        _ => false,
    }
}

fn mark_field_durations(value: Value) -> Value {
    match value {
        Value::Model(mut instance) => {
            for (_, field) in &mut instance.dict {
                let taken = std::mem::replace(field, Value::None);
                *field = match objects::as_duration(&taken) {
                    Some(duration) if duration.class == DurClass::Pydantic => {
                        objects::from_field_duration(duration.clone())
                    }
                    _ => mark_field_durations(taken),
                };
            }
            Value::Model(instance)
        }
        Value::List(items) => Value::List(items.into_iter().map(mark_field_durations).collect()),
        other => other,
    }
}

/// An exception other than `ValidationError`, for comparing with a recorded raise.
#[derive(Debug)]
pub struct Raised {
    /// The class name.
    pub class: &'static str,
    /// The message.
    pub message: String,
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

/// The class name of an exception as a `'static` text.
pub fn class_name(name: &str) -> &'static str {
    eos_coremodel::error::class_name(name)
}

impl From<&eos_pydantic::value::PyErrorValue> for Raised {
    fn from(error: &eos_pydantic::value::PyErrorValue) -> Self {
        Self {
            class: class_name(&error.class),
            message: error.message.clone(),
        }
    }
}

impl From<&SerializationError> for Raised {
    fn from(error: &SerializationError) -> Self {
        Self {
            class: error.class,
            message: error.message.clone(),
        }
    }
}

impl From<eos_coremodel::error::PyError> for Raised {
    fn from(error: eos_coremodel::error::PyError) -> Self {
        Self {
            class: error.class,
            message: error.message,
        }
    }
}

/// The classes a case names: the models of the test's step and the enums of the module.
pub struct Registry(pub pt::Registry);

impl Registry {
    /// A registry of the enums of `core/emplan.py` and the given model classes.
    pub fn new(classes: &[&Arc<ModelClass>]) -> Self {
        let mut registry = pt::Registry::default();
        for class in all_enums() {
            registry.enums.insert(class.name.clone(), Arc::clone(class));
        }
        registry.add(classes);
        Self(registry)
    }

    /// The model class of the given name.
    pub fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.0.model(name)
    }
}

/// The ten enum classes in definition order.
pub fn all_enums() -> [&'static Arc<EnumClass>; 10] {
    [
        enums::role_type(),
        enums::commodity(),
        enums::commodity_quantity(),
        enums::currency(),
        enums::instruction_status(),
        enums::control_type(),
        enums::pebc_power_envelope_limit_type(),
        enums::pebc_power_envelope_consequence_type(),
        enums::reception_status_values(),
        enums::ppbc_power_sequence_status(),
    ]
}

/// The process of a call: its context (clock, zones) and the UUIDs from 1.
pub fn in_process<T>(call: &Call, f: impl FnOnce() -> T) -> Result<T, Error> {
    let context = pt::context(call)?;
    Ok(with_context(context, || {
        eos_emplan::emplan::ids::with_counted_uuids(f)
    }))
}

/// `outcome`: `instance_outcome` and `PydanticBaseModel.model_dump_json()`.
pub fn outcome(instance: &Value) -> Result<Golden, Raised> {
    let Golden::Map(mut map) = pt::instance_outcome(instance).map_err(|e| Raised::from(&e))? else {
        unreachable!("instance_outcome is a map");
    };
    let text = coremodel::model_dump_json(instance, &DumpArgs::default(), None)?;
    map.insert("eos_dump_json".to_owned(), Golden::Str(text));
    Ok(Golden::Map(map))
}

/// `{"ok": outcome}`, `{"error": error_outcome}` or the raise of a validation.
pub fn validation_outcome(result: Result<Value, ModelError>) -> Result<Golden, Raised> {
    match result {
        Ok(instance) => Ok(Golden::map([("ok", outcome(&instance)?)])),
        Err(ModelError::Validation(error)) => Ok(Golden::map([(
            "error",
            pt::error_outcome(&error).map_err(|e| Raised::from(&e))?,
        )])),
        Err(ModelError::Raised(error)) => Err(Raised::from(&error)),
    }
}

/// A validation of `class` as the `kind` of a case names it.
pub type Validator = dyn Fn(&Arc<ModelClass>, &Golden, &str, &pt::Registry) -> ValidateResult;

/// The result of one validation, or an input without Rust form.
pub type ValidateResult = Result<Result<Value, ModelError>, NoRustForm>;

/// `model_validate`, `model_validate_json` (as `eos-pydantic` runs them), the class called
/// (`init`, [`instruction::instantiate`]) and `model_construct` (`construct`,
/// [`instruction::construct`]).
pub fn plain_validate(
    class: &Arc<ModelClass>,
    data: &Golden,
    kind: &str,
    registry: &pt::Registry,
) -> ValidateResult {
    let python = |strict: Option<bool>| {
        decode(data, registry).map(|value| model::model_validate(class, &value, strict))
    };
    match kind {
        "python" => python(None),
        "init" => decode(data, registry).map(|value| instruction::instantiate(class, &value)),
        "construct" => match decode(data, registry)? {
            Value::Dict(items) => Ok(instruction::construct(
                class,
                items
                    .iter()
                    .filter_map(|(key, value)| match key {
                        Value::Str(key) => Some((key.clone(), value.clone())),
                        _ => None,
                    })
                    .collect(),
            )),
            _ => Err(pt::NoRustForm("model_construct of no dict".to_owned())),
        },
        "strict" => python(Some(true)),
        "json" => Ok(model::model_validate_json(
            class,
            data.as_str().unwrap_or_default(),
            None,
        )),
        _ => Ok(model::model_validate_json(
            class,
            data.as_str().unwrap_or_default(),
            Some(true),
        )),
    }
}

/// A recorded call the replay does not compare, with the reason.
pub struct Skip {
    /// The case.
    pub case: &'static str,
    /// The label of the call.
    pub label: &'static str,
    /// Why.
    pub reason: &'static str,
}

/// The replay of a case: its report and the calls it skipped by a table of [`Skip`]s.
pub struct Replay {
    name: String,
    report: Report,
    skips: &'static [Skip],
    skipped: Vec<&'static str>,
}

impl Replay {
    /// The replay of the case `name`, which skips the calls of `skips` named for it.
    pub fn new(name: &str, skips: &'static [Skip]) -> Self {
        Self {
            name: name.to_owned(),
            report: Report::new(),
            skips,
            skipped: Vec::new(),
        }
    }

    /// Skips `call` if the table names it.
    pub fn skip(&mut self, call: &Call) -> bool {
        match self
            .skips
            .iter()
            .find(|skip| skip.case == self.name && skip.label == call.label)
        {
            Some(skip) => {
                call.skip(skip.reason);
                self.skipped.push(skip.label);
                true
            }
            None => false,
        }
    }

    /// Adds an outcome to the report.
    pub fn add(&mut self, outcome: Result<(), Mismatch>) {
        self.report.add(outcome);
    }

    /// Finishes the report and checks that exactly the calls of the table were skipped.
    pub fn finish(self) {
        self.report.finish();
        let mut expected: Vec<&str> = self
            .skips
            .iter()
            .filter(|skip| skip.case == self.name)
            .map(|skip| skip.label)
            .collect();
        let mut skipped = self.skipped;
        expected.sort_unstable();
        skipped.sort_unstable();
        assert_eq!(skipped, expected, "{}: the skipped calls", self.name);
    }
}

/// Replays a case of `validate(ctx, model, data, kind)` with `validator`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_validate_with(
    name: &str,
    registry: &Registry,
    skips: &'static [Skip],
    validator: &Validator,
) -> Result<(), Error> {
    let mut replay = Replay::new(name, skips);
    for call in &Case::load(name)?.calls {
        if replay.skip(call) {
            continue;
        }
        let class = registry.model(call.arg("model")?.as_str()?);
        let data = call.arg("data")?;
        let kind = call.arg("kind")?.as_str()?;
        let result = in_process(call, || validator(class, data, kind, &registry.0))?;
        let result = result.unwrap_or_else(|e| panic!("{name} {:?}: {}", call.label, e.0));
        let outcome = in_process(call, || validation_outcome(result))?;
        match (nan_dump_pin(call), outcome) {
            (Some(expected), Ok(actual)) => {
                let what = format!("{name} call {:?} with NaN and inf as None", call.label);
                replay.add(compare_identical(&what, &expected, &actual));
                call.skip(NAN_DUMP);
            }
            (_, outcome) => replay.add(call.compare_outcome(outcome)),
        }
    }
    replay.finish();
    Ok(())
}

// WAITING: eos-pydantic: strict JSON after a before model validator keeps the JSON rules.
pub const STRICT_JSON_AFTER_BEFORE: &str = "after the before validator `accept_resource_id`, \
     eos-pydantic validates the dict it returned with the strict rules of Python input (the \
     enum `commodity_quantity` needs a member: `is_instance_of`), pydantic-core keeps those of \
     the JSON input (a value of the enum)";

/// The reason the replay does not compare the input after a call that changed it, or an
/// error whose input holds the dicts it changed.
pub const INPUT_CHANGED: &str = "accept_resource_id changes the dict of the caller in Python \
     (pops `resource_id`, writes `id`); the port validates a copy and leaves the input as it was";

/// The reason of the calls [`nan_dump_pin`] compares.
//
// WAITING: eos-pydantic: `model_dump(mode="json")` keeps NaN and ±inf as floats.
pub const NAN_DUMP: &str = "eos-pydantic writes NaN and ±inf as None in `model_dump(mode=\"json\")` \
     (`json_to_python`), pydantic keeps them as floats: compared with them as None";

fn has_non_finite(value: &Golden) -> bool {
    match value {
        Golden::Float(float) => !float.is_finite(),
        Golden::List(items) => items.iter().any(has_non_finite),
        Golden::Map(map) => map.values().any(has_non_finite),
        _ => false,
    }
}

fn non_finite_as_none(value: &Golden) -> Golden {
    match value {
        Golden::Float(float) if !float.is_finite() => Golden::Null,
        Golden::List(items) => Golden::List(items.iter().map(non_finite_as_none).collect()),
        Golden::Map(map) => Golden::Map(
            map.iter()
                .map(|(key, value)| (key.clone(), non_finite_as_none(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The recorded outcome of a validation whose `dump_python_json` holds NaN or ±inf, with
/// them as `None`, the one difference of `eos-pydantic` there ([`NAN_DUMP`]); `None` for
/// any other call.
pub fn nan_dump_pin(call: &Call) -> Option<Golden> {
    let ok = call.result()?.as_map().ok()?.get("ok")?.as_map().ok()?;
    let dump = ok.get("dump_python_json")?;
    if !has_non_finite(dump) {
        return None;
    }
    let mut ok = ok.clone();
    ok.insert("dump_python_json", non_finite_as_none(dump));
    Some(Golden::Map([("ok", Golden::Map(ok))].into_iter().collect()))
}

/// Replays a case of `validate` with [`plain_validate`].
///
/// # Errors
///
/// A case that does not load.
pub fn replay_validate(
    name: &str,
    registry: &Registry,
    skips: &'static [Skip],
) -> Result<(), Error> {
    replay_validate_with(name, registry, skips, &plain_validate)
}

fn flag(options: &Map, key: &str) -> Result<Option<bool>, Error> {
    options.get(key).map(Golden::as_bool).transpose()
}

/// Replays a case of `dump(ctx, model, data, options)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_dump(name: &str, registry: &Registry, skips: &'static [Skip]) -> Result<(), Error> {
    let mut replay = Replay::new(name, skips);
    for call in &Case::load(name)?.calls {
        if replay.skip(call) {
            continue;
        }
        let class = registry.model(call.arg("model")?.as_str()?);
        let data = decode(call.arg("data")?, &registry.0).expect("a Rust form");
        let options = call.arg("options")?.as_map()?;
        let exclude_computed = flag(options, "exclude_computed_fields")?;
        let mut base = DumpOptions {
            by_alias: flag(options, "by_alias")?.unwrap_or(false),
            exclude_unset: flag(options, "exclude_unset")?.unwrap_or(false),
            exclude_defaults: flag(options, "exclude_defaults")?.unwrap_or(false),
            exclude_none: flag(options, "exclude_none")?.unwrap_or(false),
            round_trip: flag(options, "round_trip")?.unwrap_or(false),
            ..DumpOptions::default()
        };
        let args = DumpArgs {
            options: base.clone(),
            include_computed_fields: flag(options, "include_computed_fields")?.unwrap_or(true),
            exclude_computed_fields: exclude_computed,
            ..DumpArgs::default()
        };
        // `eos-pydantic` has no `exclude_computed_fields`: its `round_trip` leaves out only
        // the computed fields (as `eos-coremodel` does).
        if exclude_computed == Some(true) {
            base.round_trip = true;
        }
        let outcome = in_process(call, || -> Result<Golden, Raised> {
            let instance = model::model_validate(class, &data, None).expect("valid data");
            let raised = |e: &SerializationError| Raised::from(e);
            let python = serialize::model_dump(&instance, &base).map_err(|e| raised(&e))?;
            let python_json =
                pt_serialize::model_dump_json_mode(&instance, &base).map_err(|e| raised(&e))?;
            let json =
                pt_serialize::model_dump_json(&instance, &base, None).map_err(|e| raised(&e))?;
            let eos_python = coremodel::model_dump(&instance, &args)?;
            let eos_json = coremodel::model_dump_json(&instance, &args, None)?;
            Ok(Golden::map([
                ("python", encode(&python)),
                ("python_json", encode(&python_json)),
                ("json", Golden::Str(json)),
                ("eos_python", encode(&eos_python)),
                ("eos_json", Golden::Str(eos_json)),
            ]))
        })?;
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

fn optional_str(value: Option<&String>) -> Golden {
    value.map_or(Golden::Null, |text| Golden::Str(text.clone()))
}

fn optional_value(value: Option<&Value>) -> Golden {
    value.map_or(Golden::Null, encode)
}

/// A text of `eos-pydantic` that differs from Python's `repr` of the same metadata, pinned:
/// the description of the field `field` of `model` writes `python` where the crate writes
/// `rust`.
pub struct TextDifference {
    /// The model.
    pub model: &'static str,
    /// The field.
    pub field: &'static str,
    /// `Meta::text()` of `eos-pydantic`.
    pub rust: &'static str,
    /// `repr()` in Python.
    pub python: &'static str,
}

/// What `describe` of the target records, from a declaration; `abstract_methods` are the
/// names of `__abstractmethods__`.
pub fn description(
    class: &ModelClass,
    abstract_methods: &[&str],
    differences: &[TextDifference],
) -> Golden {
    let fields = class
        .fields
        .iter()
        .map(|field| {
            let info = &field.field;
            let (required, default, factory) = match &info.default {
                Default::Required => (true, Golden::Null, Golden::Null),
                Default::Value(value) => (false, encode(value), Golden::Null),
                Default::Factory(func, _) => (false, Golden::Null, encode(&func())),
            };
            let metadata = info
                .all_metadata()
                .iter()
                .map(|meta| {
                    let text = meta.text();
                    let known = differences
                        .iter()
                        .find(|d| d.model == class.name && d.field == field.name && d.rust == text);
                    Golden::Str(known.map_or(text, |d| d.python.to_owned()))
                })
                .collect();
            Golden::map([
                ("name", Golden::Str(field.name.clone())),
                ("required", Golden::Bool(required)),
                ("default", default),
                ("factory", factory),
                ("alias", optional_str(info.alias.as_ref())),
                // `FieldInfo` sets both from `alias` where they are not given.
                (
                    "validation_alias",
                    Golden::List(if info.validation_alias.is_empty() {
                        info.alias.iter().cloned().map(Golden::Str).collect()
                    } else {
                        info.validation_alias
                            .iter()
                            .cloned()
                            .map(Golden::Str)
                            .collect()
                    }),
                ),
                (
                    "serialization_alias",
                    optional_str(info.serialization_alias.as_ref().or(info.alias.as_ref())),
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
                (
                    "annotation",
                    Golden::Str(
                        hint::field_hint(class, &field.name)
                            .expect("a field")
                            .repr(),
                    ),
                ),
                ("metadata", Golden::List(metadata)),
                ("discriminator", optional_str(info.discriminator.as_ref())),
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
                (
                    "return_type",
                    Golden::Str(hint::from_type(&computed.return_type, true).repr()),
                ),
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
    let field_validators = class
        .field_validators
        .iter()
        .map(|validator| {
            Golden::List(vec![
                Golden::Str(validator.name.clone()),
                Golden::List(validator.fields.iter().cloned().map(Golden::Str).collect()),
                Golden::Str(validator.func.mode().to_owned()),
            ])
        })
        .collect();
    let model_validators = class
        .model_validators
        .iter()
        .map(|validator| {
            let mode = match validator.func {
                eos_pydantic::schema::ModelValidatorFn::Before(_) => "before",
                eos_pydantic::schema::ModelValidatorFn::After(_) => "after",
                eos_pydantic::schema::ModelValidatorFn::Wrap(_) => "wrap",
            };
            Golden::List(vec![
                Golden::Str(validator.name.clone()),
                Golden::Str(mode.to_owned()),
            ])
        })
        .collect();
    Golden::map([
        ("fields", Golden::List(fields)),
        ("computed", Golden::List(computed)),
        ("config", Golden::map(entries)),
        ("field_validators", Golden::List(field_validators)),
        ("model_validators", Golden::List(model_validators)),
        (
            "abstract",
            Golden::List(
                abstract_methods
                    .iter()
                    .map(|m| Golden::Str((*m).to_owned()))
                    .collect(),
            ),
        ),
    ])
}

/// Replays a case of `describe(model)`; `abstract_methods` gives the abstract methods of a
/// class by name.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_describe(
    name: &str,
    registry: &Registry,
    abstract_methods: &dyn Fn(&str) -> &'static [&'static str],
    differences: &[TextDifference],
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let model = call.arg("model")?.as_str()?;
        let class = registry.model(model);
        report.add(call.compare_result(description(class, abstract_methods(model), differences)));
    }
    report.finish();
    Ok(())
}

/// Replays the case of `enum_members(name)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_enum_members(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let enum_name = call.arg("name")?.as_str()?;
        let class = all_enums()
            .into_iter()
            .find(|class| class.name == enum_name)
            .unwrap_or_else(|| panic!("no enum {enum_name}"));
        let members = class
            .all_members()
            .iter()
            .map(|member| {
                Golden::List(vec![
                    Golden::Str(member.name().to_owned()),
                    encode(member.value()),
                ])
            })
            .collect();
        report.add(call.compare_result(Golden::List(members)));
    }
    report.finish();
    Ok(())
}

/// The classes of a step, built once.
pub fn once<T>(cell: &'static OnceLock<T>, init: impl FnOnce() -> T) -> &'static T {
    cell.get_or_init(init)
}
