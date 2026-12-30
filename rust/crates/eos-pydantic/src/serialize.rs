//! `model_dump` and `model_dump_json` of pydantic-core 2.50.5 (`src/serializers/`).
//!
//! The fields of a model dump in the order of `__dict__`, then the extra, then the computed
//! fields (`fields.rs`); `include` and `exclude` filter by key and index (`filter.rs`). A
//! value dumps by the serializer of its declared type where that one's output differs from
//! pydantic-core's inference (`infer.rs`), and by inference elsewhere, which gives the same
//! output for the values validation produces. The declared type decides for the serializer
//! function of an extension type (`ExtType::serializer`: a validated `Celsius(2.0)` is
//! `"2.0 °C"` in JSON, where inference raises), for a union of such types (each choice tried
//! as `union.rs` does, see `union_choice`), for the key of a dict in JSON (the serializer of
//! the key's type at every key position, also inside `Optional`, `Annotated`, unions and
//! tuples, see `json_key`), and for an exact `int` (an unvalidated default) where the type
//! says `float`, written as a float in JSON (`FloatSerializer`, see [`typed_floats`]).
//!
//! The recursion guard of pydantic-core (`RecursionState`, 255 on Linux) is followed as
//! well, see [`Guard`]: it counts the values dumped by inference and the models the schema
//! keeps as definitions, not the values of typed serializers. Past it the JSON dumps raise
//! "Maximum serialization depth exceeded", `model_dump` returns an inferred value as it is,
//! and `ValidationError.json()` writes `"..."`.

use crate::stack::Releasing;
use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

use num_bigint::BigInt;

use crate::json::{JsonOut, NanMode, float_json, write_json};
use crate::schema::{Default, Extra, InfNan, ModelClass, SerMode, Type};
use crate::value::{Dict, Int, ModelInstance, PyErrorValue, Value, py_eq, py_set, unhashable_type};

/// The keywords of `model_dump` and `model_dump_json`.
#[derive(Debug, Clone, Default)]
pub struct DumpOptions {
    /// `include`: a set or a dict of nested filters.
    pub include: Option<Value>,
    /// `exclude`: a set or a dict of nested filters.
    pub exclude: Option<Value>,
    /// `by_alias`.
    pub by_alias: bool,
    /// `exclude_unset`.
    pub exclude_unset: bool,
    /// `exclude_defaults`.
    pub exclude_defaults: bool,
    /// `exclude_none`.
    pub exclude_none: bool,
    /// `round_trip`.
    pub round_trip: bool,
    /// `exclude_computed_fields`: leave the computed fields out (as `round_trip` does).
    pub exclude_computed_fields: bool,
    /// `serialize_unknown` of pydantic-core: write the `str` of a value of a type it does not
    /// know, as `ValidationError.json()` does, instead of failing as the dumps do.
    pub serialize_unknown: bool,
}

/// A `PydanticSerializationError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerializationError {
    /// The class: `PydanticSerializationError`, or `OverflowError` of an int too large for a
    /// float field in `model_dump(mode="json")`.
    pub class: &'static str,
    /// The message.
    pub message: String,
}

impl std::fmt::Display for SerializationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SerializationError {}

impl eos_numeric::PyException for SerializationError {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

/// `instance.model_dump(...)` in mode `python`.
///
/// # Errors
///
/// `ValueError` "Maximum serialization depth exceeded" of a model the schema keeps as a
/// definition at the depth limit.
pub fn model_dump(instance: &Value, options: &DumpOptions) -> Result<Value, SerializationError> {
    let (slot, shared) = top(instance);
    to_python(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        slot.as_ref(),
        Guard::new(&shared, top_inf_nan(instance, InfNan::Null)),
    )
}

/// The slot of a dumped instance (its own class) and the models its schema shares.
fn top(instance: &Value) -> (Option<Type>, Vec<Arc<ModelClass>>) {
    match instance {
        Value::Model(model) => (
            Some(Type::Model(model.class.clone())),
            shared_models(&model.class),
        ),
        _ => (None, Vec::new()),
    }
}

/// The `ser_json_inf_nan` of the serializer of a dumped instance: the config of its class,
/// `default` for a value that is not a model.
fn top_inf_nan(instance: &Value, default: InfNan) -> InfNan {
    match instance {
        Value::Model(model) => model.class.config.ser_json_inf_nan,
        _ => default,
    }
}

/// `instance.model_dump(mode="json", ...)`: the JSON value as Python objects.
///
/// # Errors
///
/// Bytes that are not UTF-8; `ValueError` "Maximum serialization depth exceeded".
pub fn model_dump_json_mode(
    instance: &Value,
    options: &DumpOptions,
) -> Result<Value, SerializationError> {
    let (slot, shared) = top(instance);
    let json = to_json(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::PythonJson,
        slot.as_ref(),
        Guard::new(&shared, top_inf_nan(instance, InfNan::Null)),
    )?;
    Ok(json_to_python(json))
}

/// `pydantic_core.to_jsonable_python(value)`: [`model_dump_json_mode`] of any value, with
/// the defaults of the function: `by_alias=True` (the fields and computed fields of models
/// under their serialization aliases), `inf_nan_mode="constants"` (an inferred float that
/// is not finite stays as it is).
///
/// # Errors
///
/// Bytes that are not UTF-8; a value of an unknown type; "Maximum serialization depth
/// exceeded"; what a function of a model raises.
pub fn to_jsonable_python(value: &Value) -> Result<Value, SerializationError> {
    to_jsonable_python_with(
        value,
        &DumpOptions {
            by_alias: true,
            ..DumpOptions::default()
        },
    )
}

/// `pydantic_core.to_jsonable_python(value, include=..., exclude=..., by_alias=...,
/// exclude_none=..., round_trip=..., serialize_unknown=...)`: the options as given, so
/// `by_alias` is `false` unless set ([`to_jsonable_python`] has the function's default
/// `true`). The function takes no `exclude_unset`, `exclude_defaults` and
/// `exclude_computed_fields`; set, they apply as in a dump.
///
/// # Errors
///
/// As [`to_jsonable_python`].
pub fn to_jsonable_python_with(
    value: &Value,
    options: &DumpOptions,
) -> Result<Value, SerializationError> {
    let (slot, shared) = top(value);
    let guard = Guard::new(&shared, top_inf_nan(value, InfNan::Constants));
    let json = to_json(
        value,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::PythonJson,
        slot.as_ref(),
        guard,
    )?;
    Ok(json_to_python(json))
}

/// `instance.model_dump_json(indent=indent, ...)`.
///
/// # Errors
///
/// Bytes that are not UTF-8; "Maximum serialization depth exceeded".
pub fn model_dump_json(
    instance: &Value,
    options: &DumpOptions,
    indent: Option<usize>,
) -> Result<String, SerializationError> {
    let (slot, shared) = top(instance);
    let json = to_json(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::Serde,
        slot.as_ref(),
        Guard::new(&shared, top_inf_nan(instance, InfNan::Null)),
    )?;
    // `to_json` wrote the floats of "null" and "strings"; the rest are constants.
    Ok(write_json(&json, indent, NanMode::Constants))
}

/// `TypeAdapter(annotation).dump_python(value, mode=...)`.
pub(crate) fn adapter_dump_python(
    value: &Value,
    annotation: &Type,
    mode: SerMode,
    options: &DumpOptions,
) -> Result<Value, SerializationError> {
    let (include, exclude) = (options.include.as_ref(), options.exclude.as_ref());
    let (_, shared) = top(value);
    let guard = Guard::new(&shared, top_inf_nan(value, InfNan::Null));
    match mode {
        SerMode::Python => to_python(value, include, exclude, options, Some(annotation), guard),
        SerMode::Json => {
            let value = Releasing::new(typed_floats(
                value,
                annotation,
                FloatMode::PythonJson,
                Rules::new(include, exclude),
            )?);
            let json = to_json(
                value.get(),
                include,
                exclude,
                options,
                FloatMode::PythonJson,
                Some(annotation),
                guard,
            )?;
            Ok(json_to_python(json))
        }
    }
}

/// `TypeAdapter(annotation).dump_json(value, indent=indent)`, as text.
pub(crate) fn adapter_dump_json(
    value: &Value,
    annotation: &Type,
    indent: Option<usize>,
    options: &DumpOptions,
) -> Result<String, SerializationError> {
    let (_, shared) = top(value);
    let guard = Guard::new(&shared, top_inf_nan(value, InfNan::Null));
    let value = Releasing::new(typed_floats(
        value,
        annotation,
        FloatMode::Serde,
        Rules::new(options.include.as_ref(), options.exclude.as_ref()),
    )?);
    let json = to_json(
        value.get(),
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::Serde,
        Some(annotation),
        guard,
    )?;
    Ok(write_json(&json, indent, NanMode::Constants))
}

fn json_to_python(json: JsonOut) -> Value {
    match json {
        JsonOut::Null => Value::None,
        JsonOut::Bool(b) => Value::Bool(b),
        JsonOut::Int(int) => Value::Int(int),
        JsonOut::Float(float) => Value::Float(float),
        JsonOut::Str(text) => Value::Str(text),
        JsonOut::Array(items) => Value::List(items.into_iter().map(json_to_python).collect()),
        JsonOut::Object(pairs) => Value::Dict(Dict::from_str_pairs(
            pairs
                .into_iter()
                .map(|(k, v)| (k, json_to_python(v)))
                .collect(),
        )),
    }
}

// --------------------------------------------------------------------------------------
// The recursion guard
// --------------------------------------------------------------------------------------

/// `RECURSION_GUARD_LIMIT` of pydantic-core on Linux: a guarded value at this depth fails.
const DEPTH_LIMIT: usize = 255;

/// The recursion guard of one dump (`RecursionState`): the number of guarded values above
/// the current one, and the models the schema of the serializer in use keeps as
/// definitions. Inference guards every value (`infer.rs`, a leaf only checks the depth); a
/// model the schema references more than once is guarded too (`DefinitionRefSerializer`);
/// the other typed serializers are not.
#[derive(Clone, Copy)]
struct Guard<'a> {
    depth: usize,
    shared: &'a [Arc<ModelClass>],
    /// The `inf_nan_mode` of inference: the `ser_json_inf_nan` of the serializer in use (the
    /// dumped class, or the class of a model that inference dumps with its own serializer),
    /// "constants" for `to_jsonable_python` of a value that is not a model.
    inf_nan: InfNan,
    /// The `ser_json_inf_nan` of the float serializers of the current model: the config of
    /// its class (a model schema builds its fields with its own config).
    typed_inf_nan: InfNan,
}

impl<'a> Guard<'a> {
    fn new(shared: &'a [Arc<ModelClass>], inf_nan: InfNan) -> Self {
        Guard {
            depth: 0,
            shared,
            inf_nan,
            typed_inf_nan: inf_nan,
        }
    }

    /// The guard below a guarded value, or which guard fails at the limit.
    fn enter(self, take: &Take<'_>) -> Result<Self, Exceeded> {
        match take {
            Take::Typed(_) => Ok(self),
            Take::Shared(_) | Take::Inferred if self.depth < DEPTH_LIMIT => Ok(Guard {
                depth: self.depth + 1,
                ..self
            }),
            Take::Shared(_) => Err(Exceeded::Shared),
            Take::Inferred => Err(Exceeded::Inferred),
        }
    }
}

/// Which guard failed at the depth limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exceeded {
    /// Inference's: `model_dump` returns the value as it is, `ValidationError.json()`
    /// writes `"..."`.
    Inferred,
    /// The guard of a shared model: it raises in every mode.
    Shared,
}

/// An exception a function of the model raised, as each dump raises it: as it is in mode
/// python and json, inside "Error serializing to JSON" by `model_dump_json`
/// (`se_err_py_err` of the `PyErr`'s text).
fn raised(error: PyErrorValue, mode: Option<FloatMode>) -> SerializationError {
    match mode {
        Some(FloatMode::Serde) => SerializationError {
            class: "PydanticSerializationError",
            message: format!(
                "Error serializing to JSON: {}: {}",
                error.class, error.message
            ),
        },
        None | Some(FloatMode::PythonJson) => SerializationError {
            class: static_class(&error.class),
            message: error.message,
        },
    }
}

/// The class name of an exception as a `&'static str`: each name is allocated once for the
/// life of the process.
fn static_class(name: &str) -> &'static str {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = names.iter().find(|known| **known == name) {
        return found;
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.push(kept);
    kept
}

/// "Maximum serialization depth exceeded" as each dump raises it.
fn depth_error(mode: Option<FloatMode>) -> SerializationError {
    let message = "Maximum serialization depth exceeded";
    match mode {
        Some(FloatMode::Serde) => SerializationError {
            class: "PydanticSerializationError",
            message: format!("Error serializing to JSON: ValueError: {message}"),
        },
        None | Some(FloatMode::PythonJson) => SerializationError {
            class: "ValueError",
            message: message.into(),
        },
    }
}

/// How the serializer of a slot takes a value.
enum Take<'t> {
    /// The serializer of this type, unguarded.
    Typed(&'t Type),
    /// A model the schema keeps as a definition: guarded.
    Shared(&'t Type),
    /// Inference: guarded.
    Inferred,
}

impl<'t> Take<'t> {
    /// The type of the serializer, `None` for inference.
    fn annotation(&self) -> Option<&'t Type> {
        match self {
            Take::Typed(annotation) | Take::Shared(annotation) => Some(annotation),
            Take::Inferred => None,
        }
    }
}

/// The serializer of `slot` (`None`: inference) for `value` in a dump of `mode`: an
/// `Optional` and an `Annotated` pass to their type, a union to its choice
/// ([`union_choice`]), and a value the type does not take falls back to inference.
fn take<'t>(
    value: &Value,
    slot: Option<&'t Type>,
    shared: &[Arc<ModelClass>],
    mode: SerMode,
    rules: Rules<'_>,
) -> Take<'t> {
    let Some(annotation) = slot else {
        return Take::Inferred;
    };
    match (annotation, value) {
        // `_unsubstituted_typevar_schema`: a constrained type variable is the union of its
        // constraints; a bound or unbound one dumps by inference.
        (Type::TypeVar(variable), _) if !variable.constraints.is_empty() => {
            match union_choice(value, &variable.constraints, mode, rules) {
                Some(choice) => take(value, Some(choice), shared, mode, rules),
                None => Take::Inferred,
            }
        }
        (Type::Any | Type::TypeVar(_), _) => Take::Inferred,
        (Type::Annotated(inner, _) | Type::Bare(inner), _) => {
            take(value, Some(inner), shared, mode, rules)
        }
        (Type::Optional(_), Value::None) => Take::Typed(annotation),
        (Type::Optional(inner), _) => take(value, Some(inner), shared, mode, rules),
        (Type::Union(choices), _) => match union_choice(value, choices, mode, rules) {
            Some(choice) => take(value, Some(choice), shared, mode, rules),
            None => Take::Inferred,
        },
        // A serializer function takes every value of its slot.
        (Type::Ext(ext), _) if ext.serializer().is_some() => Take::Typed(annotation),
        (Type::Model(class), Value::Model(model)) if model.class.inherits(class) => {
            if shared.iter().any(|s| Arc::ptr_eq(s, class)) {
                Take::Shared(annotation)
            } else {
                Take::Typed(annotation)
            }
        }
        (Type::Literal(values), _) if literal_takes(values, value) => Take::Typed(annotation),
        (Type::Enum(class), Value::Enum(member)) if Arc::ptr_eq(&member.class, class) => {
            Take::Typed(annotation)
        }
        (Type::None, Value::None)
        | (Type::Bool | Type::StrictBool, Value::Bool(_))
        | (Type::Int, Value::Int(_))
        | (Type::Float, Value::Float(_) | Value::Int(_) | Value::Bool(_))
        | (Type::Str, Value::Str(_))
        | (Type::Bytes, Value::Bytes(_))
        | (Type::List(_), Value::List(_))
        | (Type::TupleOf(_) | Type::Tuple(_), Value::Tuple(_))
        | (Type::Set(_), Value::Set(_))
        | (Type::FrozenSet(_), Value::FrozenSet(_))
        | (Type::Dict(..), Value::Dict(_))
        | (Type::Ext(_), Value::Ext(_)) => Take::Typed(annotation),
        _ => Take::Inferred,
    }
}

/// The slot of the keys of a dict.
fn key_slot(annotation: Option<&Type>) -> Option<&Type> {
    match annotation? {
        Type::Dict(key, _) => Some(key),
        _ => None,
    }
}

/// The value the serializer function of an extension type returns for `value`, if the
/// slot is of such a type; its exception as each dump raises it (`PydanticSerializationError`
/// "Error calling function `{name}`: {class}: {message}", in "Error serializing to JSON" by
/// `model_dump_json`).
fn ext_serialized(
    value: &Value,
    annotation: Option<&Type>,
    mode: SerMode,
    float_mode: Option<FloatMode>,
) -> Option<Result<Value, SerializationError>> {
    let Some(Type::Ext(ext)) = annotation else {
        return None;
    };
    let serializer = ext.serializer()?;
    Some((serializer.func)(value, mode).map_err(|error| {
        let message = format!(
            "Error calling function `{}`: {}: {}",
            serializer.name, error.class, error.message
        );
        match float_mode {
            Some(FloatMode::Serde) => SerializationError {
                class: "PydanticSerializationError",
                message: format!(
                    "Error serializing to JSON: PydanticSerializationError: {message}"
                ),
            },
            None | Some(FloatMode::PythonJson) => SerializationError {
                class: "PydanticSerializationError",
                message,
            },
        }
    }))
}

/// The slot of the item at `index` of a container a typed serializer takes.
fn item_slot(annotation: Option<&Type>, index: usize) -> Option<&Type> {
    match annotation? {
        Type::List(inner)
        | Type::TupleOf(inner)
        | Type::Set(inner)
        | Type::FrozenSet(inner)
        | Type::Dict(_, inner) => Some(inner),
        Type::Tuple(types) => types.get(index),
        _ => None,
    }
}

/// The models the schema of `class` keeps as definitions: those it references more than
/// once, counting the references inside a model's schema once (`schema_gather.rs`), with
/// the return types of computed fields.
fn shared_models(class: &Arc<ModelClass>) -> Vec<Arc<ModelClass>> {
    fn visit_class(class: &ModelClass, seen: &mut Vec<(Arc<ModelClass>, usize)>) {
        for field in &class.fields {
            visit(&field.annotation, seen);
        }
        for computed in &class.computed {
            visit(&computed.return_type, seen);
        }
    }
    fn visit(annotation: &Type, seen: &mut Vec<(Arc<ModelClass>, usize)>) {
        match annotation {
            Type::Model(class) => {
                if let Some(entry) = seen.iter_mut().find(|(c, _)| Arc::ptr_eq(c, class)) {
                    entry.1 += 1;
                } else {
                    seen.push((class.clone(), 1));
                    visit_class(class, seen);
                }
            }
            Type::Optional(inner)
            | Type::List(inner)
            | Type::TupleOf(inner)
            | Type::Set(inner)
            | Type::FrozenSet(inner)
            | Type::Bare(inner)
            | Type::Annotated(inner, _) => visit(inner, seen),
            Type::Union(types) | Type::Tuple(types) => {
                for inner in types {
                    visit(inner, seen);
                }
            }
            Type::Dict(key, inner) => {
                visit(key, seen);
                visit(inner, seen);
            }
            _ => {}
        }
    }
    let mut seen = Vec::new();
    visit_class(class, &mut seen);
    seen.into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(class, _)| class)
        .collect()
}

// --------------------------------------------------------------------------------------
// Filters
// --------------------------------------------------------------------------------------

/// `is_ellipsis_like`: `...` or `True`.
fn is_all(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

/// The `TypeError` of `as_dict` and `merge_dicts` for a rule that is neither a dict nor a set,
/// with the prefix "'__all__' key of " where the rule is an `__all__` rule.
fn rule_type_error(all_rule: bool) -> PyErrorValue {
    PyErrorValue {
        class: "TypeError".into(),
        message: format!(
            "{}`include` and `exclude` must be of type `dict[str | int, <recursive> | ...] | \
             set[str | int | ...]`",
            if all_rule { "'__all__' key of " } else { "" }
        ),
    }
}

/// `merge_all_value`: the rule of `key` and of `"__all__"`, merged where both are nested
/// rules (`merge_dicts`); a key or `__all__` rule of `True` keeps the key's rule.
///
/// # Errors
///
/// The `TypeError` of `as_dict` and `merge_dicts` where a rule to merge is neither a dict
/// nor a set (a frozenset neither).
fn merge_all_value(dict: &Dict, key: &Value) -> Result<Option<Value>, PyErrorValue> {
    Ok(match (dict.get(key), dict.get_str("__all__")) {
        (Some(item), Some(all)) if is_all(item) || is_all(all) => Some(item.clone()),
        (Some(item), Some(all)) => Some(Value::Dict(merge_dicts(as_dict(item)?, all)?)),
        (Some(item), None) => Some(item.clone()),
        (None, all) => all.cloned(),
    })
}

/// `as_dict`: a dict rule as it is, a set rule as a dict of `True` (`...`).
///
/// # Errors
///
/// `TypeError` for a rule of another type, a frozenset included.
fn as_dict(rule: &Value) -> Result<Dict, PyErrorValue> {
    match rule {
        Value::Dict(dict) => Ok(dict.clone()),
        Value::Set(items) => {
            let mut dict = Dict::new();
            for item in items {
                dict.insert(item.clone(), Value::Bool(true));
            }
            Ok(dict)
        }
        _ => Err(rule_type_error(false)),
    }
}

/// `merge_dicts`: the `__all__` rule added to the rules of one key. An `__all__` rule of
/// `True` adds nothing.
///
/// # Errors
///
/// `TypeError` where a rule of the key to merge is neither a dict nor a set, and with the
/// prefix "'__all__' key of " where the `__all__` rule is neither.
fn merge_dicts(mut item: Dict, all: &Value) -> Result<Dict, PyErrorValue> {
    match all {
        Value::Dict(all) => {
            for (all_key, all_value) in all.iter() {
                match item.get(all_key) {
                    Some(item_value) if is_all(item_value) => {}
                    Some(item_value) => {
                        let merged = merge_dicts(as_dict(item_value)?, all_value)?;
                        item.insert(all_key.clone(), Value::Dict(merged));
                    }
                    None => item.insert(all_key.clone(), all_value.clone()),
                }
            }
        }
        Value::Set(items) => {
            for all_key in items {
                if item.get(all_key).is_none() {
                    item.insert(all_key.clone(), Value::Bool(true));
                }
            }
        }
        all if is_all(all) => {}
        _ => return Err(rule_type_error(true)),
    }
    Ok(item)
}

/// `map_negative_indices` for a sequence of `len` items: each key of a dict or set rule
/// becomes `key.__mod__(len)`, the key itself where that raises. An int, a bool and a
/// member of an int enum become the int `key % len` (Python's modulo: -1 is the last item,
/// `len + 1` the second), a float the float `key % len` (`-1.0` is `len - 1.0`, which names
/// that index); where `len` is 0 the modulo raises and the key stays. Other keys have no
/// `__mod__` and stay, except a str or bytes key with a printf conversion, which Python
/// formats with `len` (`"%d"` becomes `"3"`); the port keeps it, and a str names no index
/// either way.
fn resolve_indices(rule: Option<&Value>, len: usize) -> Option<Value> {
    let index = |key: &Value| -> Value {
        if len == 0 {
            return key.clone();
        }
        let number = match key {
            Value::Enum(member) if member.class.kind.is_int() => member.value(),
            other => other,
        };
        let int = match number {
            Value::Int(int) => int.to_big(),
            Value::Bool(b) => BigInt::from(u8::from(*b)),
            Value::Float(float) => {
                #[allow(clippy::cast_precision_loss, reason = "float(len) of float.__mod__")]
                let divisor = len as f64;
                // `float_rem`: `fmod`, moved to the sign of the divisor; a zero is +0.0.
                let rest = float % divisor;
                return Value::Float(if rest == 0.0 {
                    0.0
                } else if rest < 0.0 {
                    rest + divisor
                } else {
                    rest
                });
            }
            _ => return key.clone(),
        };
        let len = BigInt::from(len);
        Value::Int(Int::from_big(((int % &len) + &len) % &len))
    };
    rule.map(|rule| match rule {
        Value::Dict(dict) => {
            let mut resolved = Dict::new();
            for (key, value) in dict.iter() {
                resolved.insert(index(key), value.clone());
            }
            Value::Dict(resolved)
        }
        Value::Set(items) => Value::Set(py_set(items.iter().map(index).collect())),
        // A frozenset, list or tuple rule keeps its indices (`downcast::<PySet>` fails).
        other => other.clone(),
    })
}

/// `rule.__contains__(key)`: `None` where the rule has no `__contains__` (a model, an
/// extension value, a number, an enum member without the str mixin), else what the call
/// returns or raises.
fn py_contains(rule: &Value, key: &Value) -> Option<Result<bool, PyErrorValue>> {
    let type_error = |message: String| PyErrorValue {
        class: "TypeError".into(),
        message,
    };
    let text = |value: &Value| -> Option<String> {
        match value {
            Value::Str(text) => Some(text.clone()),
            Value::Enum(member) if member.class.kind.is_str() => match member.value() {
                Value::Str(text) => Some(text.clone()),
                _ => None,
            },
            _ => None,
        }
    };
    Some(match rule {
        Value::Set(items) | Value::FrozenSet(items) | Value::List(items) | Value::Tuple(items) => {
            Ok(items.iter().any(|item| py_eq(item, key)))
        }
        Value::Dict(dict) => Ok(dict.get(key).is_some()),
        Value::Str(_) | Value::Enum(_) => {
            let haystack = text(rule)?;
            match text(key) {
                Some(needle) => Ok(haystack.contains(&needle)),
                None => Err(type_error(format!(
                    "'in <string>' requires string as left operand, not {}",
                    key.type_name()
                ))),
            }
        }
        Value::Bytes(bytes) => match key {
            Value::Bytes(needle) => Ok(needle.is_empty()
                || bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_slice())),
            Value::Bool(_) | Value::Int(_) => {
                let byte = match key {
                    Value::Bool(b) => Some(u8::from(*b)),
                    Value::Int(int) => u8::try_from(int.to_big()).ok(),
                    _ => None,
                };
                match byte {
                    Some(byte) => Ok(bytes.contains(&byte)),
                    None => Err(PyErrorValue {
                        class: "ValueError".into(),
                        message: "byte must be in range(0, 256)".into(),
                    }),
                }
            }
            other => Err(type_error(format!(
                "a bytes-like object is required, not '{}'",
                other.type_name()
            ))),
        },
        _ => return None,
    })
}

/// `check_contains`: whether `key` or `"__all__"` is in a rule that is not a dict, by its
/// `__contains__`. `None` where the rule has none or the call for `key` raises; what the
/// call for `"__all__"` raises propagates (a bytes rule: "a bytes-like object is required,
/// not 'str'").
fn check_contains(rule: &Value, key: &Value) -> Result<Option<bool>, PyErrorValue> {
    match py_contains(rule, key) {
        None | Some(Err(_)) => Ok(None),
        Some(Ok(true)) => Ok(Some(true)),
        Some(Ok(false)) => match py_contains(rule, &Value::Str("__all__".into())) {
            Some(found) => found.map(Some),
            None => Ok(None),
        },
    }
}

/// The rules for the value of one key: its include and its exclude.
type NextFilters = (Option<Value>, Option<Value>);

/// `SchemaFilter.filter` without schema-level filters: `None` to omit the key, else the
/// include and exclude of its value. The exclude rule is looked at first.
///
/// # Errors
///
/// What merging a dict rule raises (`merge_all_value`), what `check_contains` raises, and
/// `TypeError` "`include` argument must be a set or dict." (or `exclude`) for a rule that is
/// neither `None`, a dict nor a rule `check_contains` can look into.
fn key_filter(
    key: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
) -> Result<Option<NextFilters>, PyErrorValue> {
    let not_a_rule = |name: &str| PyErrorValue {
        class: "TypeError".into(),
        message: format!("`{name}` argument must be a set or dict."),
    };
    let mut next_exclude = None;
    if let Some(exclude) = exclude {
        match exclude {
            Value::None => {}
            Value::Dict(dict) => {
                if let Some(value) = merge_all_value(dict, key)? {
                    if is_all(&value) {
                        return Ok(None);
                    }
                    next_exclude = Some(value);
                }
            }
            other => match check_contains(other, key)? {
                Some(true) => return Ok(None),
                Some(false) => {}
                None => return Err(not_a_rule("exclude")),
            },
        }
    }
    if let Some(include) = include {
        match include {
            Value::None => {}
            Value::Dict(dict) => {
                return Ok(match merge_all_value(dict, key)? {
                    Some(value) if is_all(&value) => Some((None, next_exclude)),
                    Some(value) => Some((Some(value), next_exclude)),
                    None => None,
                });
            }
            other => {
                return match check_contains(other, key)? {
                    Some(true) => Ok(Some((None, next_exclude))),
                    Some(false) => Ok(None),
                    None => Err(not_a_rule("include")),
                };
            }
        }
    }
    Ok(Some((None, next_exclude)))
}

// --------------------------------------------------------------------------------------
// Models
// --------------------------------------------------------------------------------------

/// One entry of a model's dump: key, value to dump, its filters, and the type it is dumped
/// as.
struct Entry<'a> {
    key: String,
    /// The field or extra value, borrowed; what a function returned, owned.
    value: Cow<'a, Value>,
    include: Option<Value>,
    exclude: Option<Value>,
    /// The type whose serializer pydantic-core uses: the field's annotation, the return type
    /// of a computed field or of a field serializer; `None` for an extra and after a field
    /// serializer without a return annotation.
    annotation: Option<Type>,
}

/// An owned value of an entry (a field serializer's or a computed field's result) is
/// released without recursion.
impl Drop for Entry<'_> {
    fn drop(&mut self) {
        if let Cow::Owned(value) = std::mem::replace(&mut self.value, Cow::Owned(Value::None)) {
            crate::stack::drop_deep(value);
        }
    }
}

/// `retry_with_lax_check` of a union choice: true for a model, an int, a tuple and an
/// enum of ints (its value serializer is the int one), and for a list, an `Optional` and a
/// union holding one; false for the rest (a float, a str, a dict, a set, a literal).
fn retries_lax(annotation: &Type) -> bool {
    match annotation {
        Type::Model(_) | Type::Int | Type::Tuple(_) | Type::TupleOf(_) => true,
        Type::Enum(class) => class.kind.is_int(),
        Type::List(inner)
        | Type::Optional(inner)
        | Type::Annotated(inner, _)
        | Type::Bare(inner) => retries_lax(inner),
        Type::Union(choices) => choices.iter().any(retries_lax),
        Type::TypeVar(variable) => variable.constraints.iter().any(retries_lax),
        _ => false,
    }
}

/// Whether the serializer of `annotation` takes `value` in a dump of `mode` with the check
/// of a union choice on (`SerCheck::Strict`, or `SerCheck::Lax` with `lax`, which lets
/// `IsType::Subclass` pass: a bool or a member of an int enum for an `int`, these and an
/// exact `int` for a `float`).
///
/// A serializer function is called: it takes the value unless it raises (the exception is
/// a failed choice, `UnionChoices::serialize`). The dump calls it again for the choice it
/// takes, so a function runs twice where pydantic-core runs it once. Every other
/// serializer takes `None` (`on_fallback_py` lets `None` pass with the check on), at every
/// depth of the value.
fn serializes<'t>(
    value: &Value,
    annotation: &'t Type,
    lax: bool,
    mode: SerMode,
    rules: Rules<'_>,
) -> bool {
    // A sequence checks the items its rules keep, each under its own rules.
    let sequence = |items: &[Value], item_type: &dyn Fn(usize) -> Option<&'t Type>| {
        let item_rules = ItemRules::new(rules, items.len());
        items
            .iter()
            .enumerate()
            .all(|(index, item)| match item_rules.at(index) {
                Ok(None) => true,
                Ok(Some(next)) => item_type(index).is_some_and(|item_type| {
                    serializes(item, item_type, lax, mode, Rules::of(&next))
                }),
                Err(_) => false,
            })
    };
    match (annotation, value) {
        (Type::Ext(ext), _) if ext.serializer().is_some() => matches!(
            ext_serialized(value, Some(annotation), mode, None),
            Some(Ok(_))
        ),
        (Type::TypeVar(variable), _) if !variable.constraints.is_empty() => variable
            .constraints
            .iter()
            .any(|choice| serializes(value, choice, lax, mode, rules)),
        (Type::Annotated(inner, _) | Type::Bare(inner), _) => {
            serializes(value, inner, lax, mode, rules)
        }
        (Type::Optional(inner), _) => {
            matches!(value, Value::None) || serializes(value, inner, lax, mode, rules)
        }
        (Type::Union(choices), _) => choices
            .iter()
            .any(|choice| serializes(value, choice, lax, mode, rules)),
        (Type::Any | Type::TypeVar(_), _)
        | (_, Value::None)
        | (Type::Bool | Type::StrictBool, Value::Bool(_))
        | (Type::Int, Value::Int(_))
        | (Type::Float, Value::Float(_))
        | (Type::Str, Value::Str(_))
        | (Type::Bytes, Value::Bytes(_)) => true,
        // `IsType::Subclass`, which only `SerCheck::Lax` takes: a bool and a member of an
        // int enum for an int; an exact int, a bool and such a member for a float.
        (Type::Int | Type::Float, Value::Bool(_)) | (Type::Float, Value::Int(_)) => lax,
        (Type::Int | Type::Float, Value::Enum(member)) if member.class.kind.is_int() => lax,
        (Type::List(inner), Value::List(items)) | (Type::TupleOf(inner), Value::Tuple(items)) => {
            sequence(items, &|_| Some(inner))
        }
        // A set filters none and passes its rules on to its items.
        (Type::Set(inner), Value::Set(items))
        | (Type::FrozenSet(inner), Value::FrozenSet(items)) => items
            .iter()
            .all(|item| serializes(item, inner, lax, mode, rules)),
        (Type::Tuple(types), Value::Tuple(items)) => {
            types.len() == items.len() && sequence(items, &|index| types.get(index))
        }
        (Type::Dict(key, inner), Value::Dict(dict)) => {
            dict.iter()
                .all(|(k, v)| match key_filter(k, rules.include, rules.exclude) {
                    Ok(None) => true,
                    Ok(Some(next)) => {
                        serializes(k, key, lax, mode, Rules::default())
                            && serializes(v, inner, lax, mode, Rules::of(&next))
                    }
                    Err(_) => false,
                })
        }
        (Type::Literal(values), _) => literal_takes(values, value),
        (Type::Enum(class), Value::Enum(member)) => Arc::ptr_eq(&member.class, class),
        // `SerCheck::Strict` takes the class itself, `SerCheck::Lax` a subclass too.
        (Type::Model(class), Value::Model(model)) if lax => model.class.inherits(class),
        (Type::Model(class), Value::Model(model)) => Arc::ptr_eq(&model.class, class),
        _ => false,
    }
}

/// The include and exclude rules at one level of a dump.
#[derive(Clone, Copy, Default)]
struct Rules<'a> {
    include: Option<&'a Value>,
    exclude: Option<&'a Value>,
}

impl<'a> Rules<'a> {
    fn new(include: Option<&'a Value>, exclude: Option<&'a Value>) -> Self {
        Self { include, exclude }
    }

    fn of(next: &'a NextFilters) -> Self {
        Self::new(next.0.as_ref(), next.1.as_ref())
    }
}

/// The rules of the items of a sequence (`SchemaFilter` of a list or tuple, its indices
/// resolved against the length).
struct ItemRules {
    include: Option<Value>,
    exclude: Option<Value>,
    any: bool,
}

impl ItemRules {
    fn new(rules: Rules<'_>, len: usize) -> Self {
        Self {
            include: resolve_indices(rules.include, len),
            exclude: resolve_indices(rules.exclude, len),
            any: rules.include.is_some() || rules.exclude.is_some(),
        }
    }

    /// The rules of the item at `index`, `None` where they leave it out.
    fn at(&self, index: usize) -> Result<Option<NextFilters>, PyErrorValue> {
        if !self.any {
            return Ok(Some((None, None)));
        }
        let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
        key_filter(&key, self.include.as_ref(), self.exclude.as_ref())
    }
}

/// Whether the literal serializer takes `value` with the check on (`LiteralSerializer::check`):
/// an int that is not a bool (an int enum member too) among the expected ints that fit an
/// `i64`, a str (a str enum member too) among the expected strs, else a value equal to one of
/// the other expected values (a bool, a larger int, any other object), by `list.__contains__`.
/// So `True` passes for `Literal[True]` and for no `Literal[1]`, `1` passes for both, and
/// `1.0` for neither.
fn literal_takes(expected: &[Value], value: &Value) -> bool {
    fn small_int(value: &Value) -> Option<i64> {
        match value {
            Value::Int(int) => int.as_i64(),
            Value::Enum(member) if member.class.kind.is_int() => small_int(member.value()),
            _ => None,
        }
    }
    fn text(value: &Value) -> Option<&str> {
        match value {
            Value::Str(text) => Some(text.as_str()),
            Value::Enum(member) if member.class.kind.is_str() => text(member.value()),
            _ => None,
        }
    }
    let mut others = Vec::new();
    let mut ints = Vec::new();
    let mut strs = Vec::new();
    for item in expected {
        if matches!(item, Value::Bool(_)) {
            others.push(item);
        } else if let Some(int) = small_int(item) {
            ints.push(int);
        } else if let Some(text) = text(item) {
            strs.push(text);
        } else {
            others.push(item);
        }
    }
    if !matches!(value, Value::Bool(_))
        && let Some(int) = small_int(value)
        && ints.contains(&int)
    {
        return true;
    }
    if let Some(text) = text(value)
        && strs.contains(&text)
    {
        return true;
    }
    // A comparison that raises fails the choice, as an error of a union choice does.
    others
        .iter()
        .any(|other| crate::value::try_py_eq(value, other).unwrap_or(false))
}

/// The choice of a union that serializes `value` in a dump of `mode`: the first that takes
/// it exactly (`SerCheck::Strict`), else, only where a choice asks for it
/// (`retry_with_lax_check`, see [`retries_lax`]), the first that takes it at
/// all (`SerCheck::Lax`); `None` where no choice takes it, and the value dumps by
/// inference (see [`serializes`]).
fn union_choice<'t>(
    value: &Value,
    choices: &'t [Type],
    mode: SerMode,
    rules: Rules<'_>,
) -> Option<&'t Type> {
    choices
        .iter()
        .find(|choice| serializes(value, choice, false, mode, rules))
        .or_else(|| {
            choices
                .iter()
                .any(retries_lax)
                .then(|| {
                    choices
                        .iter()
                        .find(|choice| serializes(value, choice, true, mode, rules))
                })
                .flatten()
        })
}

/// Which output of pydantic-core a JSON dump stands for: `model_dump_json` (serde) or
/// `model_dump(mode="json")` (`to_python` in JSON mode). Their float serializers differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FloatMode {
    /// `serde_serialize`: whatever `float(value)` takes is written as a float (an int, a
    /// bool); an int too large keeps its inferred form.
    Serde,
    /// `to_python` in JSON mode: an exact int becomes a float, or raises `OverflowError`
    /// when too large; a bool becomes `1.0` or `0.0`, as in [`Self::Serde`].
    PythonJson,
}

/// The value as the float serializers of its type write it (`FloatSerializer`): an
/// unvalidated default `18` of a `float` field dumps as `18.0`. A union serializes with its
/// first choice that takes the value exactly (`SerCheck::Strict`), else with its first choice
/// that takes it at all (`SerCheck::Lax`, where an int passes for a float) if one of its
/// choices asks for it ([`retries_lax`]); otherwise the value keeps its inferred form.
///
/// # Errors
///
/// `OverflowError` of an int beyond `f64` in [`FloatMode::PythonJson`].
fn typed_floats<'t>(
    value: &Value,
    annotation: &'t Type,
    mode: FloatMode,
    rules: Rules<'_>,
) -> Result<Value, SerializationError> {
    // The items the rules leave out stay as they are: the dump leaves them out (and raises
    // the error of a rule itself).
    let sequence = |items: &[Value],
                    item_type: &dyn Fn(usize) -> Option<&'t Type>|
     -> Result<Vec<Value>, SerializationError> {
        let item_rules = ItemRules::new(rules, items.len());
        let mut output = Releasing::new(Vec::with_capacity(items.len()));
        for (index, item) in items.iter().enumerate() {
            let typed = match (item_rules.at(index), item_type(index)) {
                (Ok(Some(next)), Some(item_type)) => {
                    typed_floats(item, item_type, mode, Rules::of(&next))?
                }
                _ => item.clone(),
            };
            output.get_mut().push(typed);
        }
        Ok(output.take())
    };
    let set = |items: &[Value], inner: &Type| -> Result<Vec<Value>, SerializationError> {
        let mut output = Releasing::new(Vec::with_capacity(items.len()));
        for item in items {
            let typed = typed_floats(item, inner, mode, rules)?;
            output.get_mut().push(typed);
        }
        Ok(output.take())
    };
    Ok(match (annotation, value) {
        (Type::Union(choices), _) => match union_choice(value, choices, SerMode::Json, rules) {
            Some(choice) => typed_floats(value, choice, mode, rules)?,
            None => value.clone(),
        },
        (Type::TypeVar(variable), _) if !variable.constraints.is_empty() => {
            match union_choice(value, &variable.constraints, SerMode::Json, rules) {
                Some(choice) => typed_floats(value, choice, mode, rules)?,
                None => value.clone(),
            }
        }
        (Type::Float, Value::Int(int)) => match (int.to_f64(), mode) {
            (Some(float), _) => Value::Float(float),
            (None, FloatMode::Serde) => value.clone(),
            (None, FloatMode::PythonJson) => {
                return Err(SerializationError {
                    class: "OverflowError",
                    message: "int too large to convert to float".into(),
                });
            }
        },
        // The int serializer takes a bool as an int subclass and writes its int.
        (Type::Int, Value::Bool(b)) => Value::Int(Int::Small(i64::from(*b))),
        // The float serializer takes a bool as a float in both JSON modes.
        (Type::Float, Value::Bool(b)) => Value::Float(if *b { 1.0 } else { 0.0 }),
        // A member of an int enum is an int subclass: the int and float serializers write
        // its value (`extract`).
        (Type::Int | Type::Float, Value::Enum(member)) if member.class.kind.is_int() => {
            typed_floats(member.value(), annotation, mode, rules)?
        }
        (Type::Annotated(inner, _) | Type::Bare(inner), _) => {
            typed_floats(value, inner, mode, rules)?
        }
        (Type::Optional(inner), _) if !matches!(value, Value::None) => {
            typed_floats(value, inner, mode, rules)?
        }
        (Type::List(inner), Value::List(items)) => Value::List(sequence(items, &|_| Some(inner))?),
        (Type::TupleOf(inner), Value::Tuple(items)) => {
            Value::Tuple(sequence(items, &|_| Some(inner))?)
        }
        (Type::Tuple(types), Value::Tuple(items)) if types.len() == items.len() => {
            Value::Tuple(sequence(items, &|index| types.get(index))?)
        }
        (Type::Set(inner), Value::Set(items)) => Value::Set(set(items, inner)?),
        (Type::FrozenSet(inner), Value::FrozenSet(items)) => Value::FrozenSet(set(items, inner)?),
        (Type::Dict(_, inner), Value::Dict(dict)) => {
            let mut output = Releasing::new(Dict::new());
            for (key, item) in dict.iter() {
                let typed = match key_filter(key, rules.include, rules.exclude) {
                    Ok(Some(next)) => typed_floats(item, inner, mode, Rules::of(&next))?,
                    _ => item.clone(),
                };
                output.get_mut().insert(key.clone(), typed);
            }
            Value::Dict(output.take())
        }
        _ => value.clone(),
    })
}

/// The entries of a model dump (`GeneralFieldsSerializer.serialize_iterators` and
/// `ComputedFields.serialize`).
///
/// Each entry is dumped by `each` as soon as it is built, as pydantic-core dumps the fields
/// one by one: the first exception (of a filter, `exclude_if`, a factory, a field
/// serializer, a computed property or of `each`) ends the dump, and no later property runs.
fn model_entries(
    model: &ModelInstance,
    class: &ModelClass,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
    raise: &dyn Fn(PyErrorValue) -> SerializationError,
    each: &mut dyn FnMut(Entry<'_>) -> Result<(), SerializationError>,
) -> Result<(), SerializationError> {
    if class.root {
        // A root model dumps as its root.
        return Ok(());
    }
    for (key, value) in &model.dict {
        let Some(field) = class.field(key) else {
            continue;
        };
        if field.field.exclude {
            continue;
        }
        let key_value = Value::Str(key.clone());
        let (next_include, next_exclude) = match key_filter(&key_value, include, exclude) {
            Ok(Some(filters)) => filters,
            Ok(None) => continue,
            Err(error) => {
                return Err(raise(error));
            }
        };
        if options.exclude_unset && !model.fields_set.iter().any(|f| f == key) {
            continue;
        }
        if options.exclude_none && matches!(value, Value::None) {
            continue;
        }
        if let Some(predicate) = &field.field.exclude_if {
            match predicate(value) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    return Err(raise(error));
                }
            }
        }
        let field_serializer = class
            .field_serializers
            .iter()
            .find(|s| s.fields.iter().any(|f| f == key || f == "*"));
        // pydantic sets a field serializer as the `serialization` of the `with_default`
        // schema: the field's serializer is then the function serializer, whose
        // `get_default` is `None`, so `exclude_default` keeps the field and calls no factory.
        let exclude_default = !field.field.keep_default
            && (options.exclude_defaults || (field.field.omit_default && !options.exclude_unset));
        if exclude_default && field_serializer.is_none() {
            let default = match &field.field.default {
                Default::Required => None,
                Default::Value(default) => Some(default.clone()),
                Default::Factory(factory, _) => match factory() {
                    Ok(default) => Some(default),
                    // `exclude_default` calls the factory: its exception ends the dump.
                    Err(error) => {
                        return Err(raise(error));
                    }
                },
            };
            // `exclude_default`: `value == default`, whose exception ends the dump.
            if let Some(default) = default {
                match crate::value::try_py_eq(value, &default) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => return Err(raise(error)),
                }
            }
        }
        let serialized_key = if options.by_alias {
            field
                .field
                .serialization_alias
                .clone()
                .or_else(|| field.field.alias.clone())
                .unwrap_or_else(|| key.clone())
        } else {
            key.clone()
        };
        let (value, annotation) = match field_serializer {
            Some(serializer) => match (serializer.func)(model, value) {
                Ok(dumped) => (Cow::Owned(dumped), serializer.return_type.clone()),
                // `FunctionPlainSerializer` raises what the function raised inside a
                // `PydanticSerializationError`.
                Err(error) => {
                    return Err(raise(PyErrorValue {
                        class: "PydanticSerializationError".into(),
                        message: format!(
                            "Error calling function `{}`: {}: {}",
                            serializer.name, error.class, error.message
                        ),
                    }));
                }
            },
            None => (Cow::Borrowed(value), Some(field.annotation.clone())),
        };
        each(Entry {
            key: serialized_key,
            value,
            include: next_include,
            exclude: next_exclude,
            annotation,
        })?;
    }
    // The serializer writes the extra only for a class with `extra="allow"`
    // (`FieldsMode::ModelExtra`), not the extra a call's `extra="allow"` kept.
    let extra = model
        .extra
        .iter()
        .flatten()
        .filter(|_| class.config.extra == Extra::Allow);
    for (key, value) in extra {
        let key_value = Value::Str(key.clone());
        let (next_include, next_exclude) = match key_filter(&key_value, include, exclude) {
            Ok(Some(filters)) => filters,
            Ok(None) => continue,
            Err(error) => {
                return Err(raise(error));
            }
        };
        if options.exclude_none && matches!(value, Value::None) {
            continue;
        }
        each(Entry {
            key: key.clone(),
            value: Cow::Borrowed(value),
            annotation: None,
            include: next_include,
            exclude: next_exclude,
        })?;
    }
    // `ComputedFields.serialize`: none in round trip mode or with `exclude_computed_fields`.
    if !options.round_trip && !options.exclude_computed_fields {
        for computed in &class.computed {
            let key_value = Value::Str(computed.name.clone());
            let (next_include, next_exclude) = match key_filter(&key_value, include, exclude) {
                Ok(Some(filters)) => filters,
                Ok(None) => continue,
                Err(error) => {
                    return Err(raise(error));
                }
            };
            let value = match (computed.func)(model) {
                Ok(value) => value,
                Err(error) => {
                    return Err(raise(error));
                }
            };
            if options.exclude_none && matches!(value, Value::None) {
                continue;
            }
            let value = Cow::Owned(value);
            // `ComputedField::serialize`: the alias by alias, the property name otherwise.
            let key = match (&computed.alias, options.by_alias) {
                (Some(alias), true) => alias.clone(),
                _ => computed.name.clone(),
            };
            each(Entry {
                key,
                value,
                include: next_include,
                exclude: next_exclude,
                annotation: Some(computed.return_type.clone()),
            })?;
        }
    }
    Ok(())
}

/// The options that apply to nested models (`exclude_*` and `by_alias` pass down).
fn nested(options: &DumpOptions) -> DumpOptions {
    DumpOptions {
        include: None,
        exclude: None,
        ..options.clone()
    }
}

// --------------------------------------------------------------------------------------
// Python mode
// --------------------------------------------------------------------------------------

/// `PySet::new` of the dumped items: the `TypeError` of the first unhashable item (a model
/// dumps to a dict) and the exception of a comparison of items of one hash.
fn hashed_set(items: Vec<Value>) -> Result<Vec<Value>, SerializationError> {
    crate::value::try_py_set(items).map_err(|error| raised(error, None))
}

fn to_python(
    value: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
    slot: Option<&Type>,
    guard: Guard<'_>,
) -> Result<Value, SerializationError> {
    let take = take(
        value,
        slot,
        guard.shared,
        SerMode::Python,
        Rules::new(include, exclude),
    );
    let inner = match guard.enter(&take) {
        Ok(inner) => inner,
        // Inference in mode python returns the value as it is (`infer_to_python_known`).
        Err(Exceeded::Inferred) => return Ok(value.clone()),
        Err(Exceeded::Shared) => return Err(depth_error(None)),
    };
    let annotation = take.annotation();
    if let Some(output) = ext_serialized(value, annotation, SerMode::Python, None) {
        return to_python(&output?, include, exclude, options, None, inner);
    }
    // `SequenceFilter`: a list or tuple filters its items by index, the rules' negative
    // indices resolved against its length; a set filters none, and passes its rules on to
    // its items where it is typed (`SetSerializer`) and none where inferred (`serialize_seq`).
    let items = |items: &[Value], indexed: bool| -> Result<Vec<Value>, SerializationError> {
        let (include, exclude) = if indexed {
            (
                resolve_indices(include, items.len()),
                resolve_indices(exclude, items.len()),
            )
        } else if annotation.is_some() {
            (include.cloned(), exclude.cloned())
        } else {
            (None, None)
        };
        // The items dumped are released without recursion where a later one fails.
        let mut output = Releasing::new(Vec::with_capacity(items.len()));
        for (index, item) in items.iter().enumerate() {
            let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
            let filters = if indexed {
                key_filter(&key, include.as_ref(), exclude.as_ref())
                    .map_err(|error| raised(error, None))?
            } else {
                Some((include.clone(), exclude.clone()))
            };
            if let Some((next_include, next_exclude)) = filters {
                let dumped = to_python(
                    item,
                    next_include.as_ref(),
                    next_exclude.as_ref(),
                    options,
                    item_slot(annotation, index),
                    inner,
                )?;
                output.get_mut().push(dumped);
            }
        }
        Ok(output.take())
    };
    Ok(match value {
        Value::Model(model) => {
            // Inference dumps a model with the serializer of its own class, a typed slot with
            // the serializer of its class (the fields of a base for an instance of a subclass).
            let class = match annotation {
                Some(Type::Model(class)) => class,
                _ => &model.class,
            };
            let own;
            let inner = if annotation.is_some() {
                inner
            } else {
                own = shared_models(&model.class);
                Guard {
                    shared: &own,
                    ..inner
                }
            };
            if class.root {
                let root = model.dict.first().map_or(&Value::None, |(_, v)| v);
                let root_slot = class.fields.first().map(|f| &f.annotation);
                return to_python(root, include, exclude, options, root_slot, inner);
            }
            let nested_options = nested(options);
            // The entries dumped are released without recursion where a later one fails.
            let mut dict = Releasing::new(Dict::new());
            model_entries(
                model,
                class,
                include,
                exclude,
                options,
                &|error| raised(error, None),
                &mut |mut entry| {
                    let dumped = to_python(
                        &entry.value,
                        entry.include.as_ref(),
                        entry.exclude.as_ref(),
                        &nested_options,
                        entry.annotation.as_ref(),
                        inner,
                    )?;
                    dict.get_mut()
                        .insert(Value::Str(std::mem::take(&mut entry.key)), dumped);
                    Ok(())
                },
            )?;
            Value::Dict(dict.take())
        }
        Value::List(list) => Value::List(items(list, true)?),
        Value::Tuple(tuple) => Value::Tuple(items(tuple, true)?),
        Value::Set(set) => Value::Set(hashed_set(items(set, false)?)?),
        Value::FrozenSet(set) => Value::FrozenSet(hashed_set(items(set, false)?)?),
        Value::Dict(dict) => {
            let mut output = Releasing::new(Dict::new());
            for (key, item) in dict.iter() {
                let Some((next_include, next_exclude)) =
                    key_filter(key, include, exclude).map_err(|error| raised(error, None))?
                else {
                    continue;
                };
                // `new_dict.set_item(key, value)` after both dumps: a dumped key without a
                // hash (a frozen model dumps to a dict) raises `TypeError` there.
                let dumped_key = Releasing::new(to_python(
                    key,
                    None,
                    None,
                    options,
                    key_slot(annotation),
                    inner,
                )?);
                let dumped_item = to_python(
                    item,
                    next_include.as_ref(),
                    next_exclude.as_ref(),
                    options,
                    item_slot(annotation, 0),
                    inner,
                )?;
                output
                    .get_mut()
                    .try_insert(dumped_key.take(), dumped_item)
                    .map_err(|error| raised(error, None))?;
            }
            Value::Dict(output.take())
        }
        other => other.clone(),
    })
}

// --------------------------------------------------------------------------------------
// JSON mode
// --------------------------------------------------------------------------------------

/// Returns the JSON of a value by inference, as `ValidationError.json()` writes an input.
///
/// # Errors
///
/// Bytes that are not UTF-8.
pub fn infer_json(value: &Value) -> Result<JsonOut, SerializationError> {
    let options = DumpOptions {
        serialize_unknown: true,
        ..DumpOptions::default()
    };
    to_json(
        value,
        None,
        None,
        &options,
        FloatMode::Serde,
        None,
        Guard::new(&[], InfNan::Constants),
    )
}

/// `infer_serialize` of a value of an unknown type (`ObType::Unknown`).
fn unknown_json(
    text: String,
    class_repr: &str,
    options: &DumpOptions,
) -> Result<JsonOut, SerializationError> {
    if options.serialize_unknown {
        Ok(JsonOut::Str(text))
    } else {
        Err(SerializationError {
            class: "PydanticSerializationError",
            message: format!("Unable to serialize unknown type: {class_repr}"),
        })
    }
}

fn bytes_json(bytes: &[u8], mode: FloatMode) -> Result<String, SerializationError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|e| match mode {
            FloatMode::Serde => SerializationError {
                class: "PydanticSerializationError",
                message: format!("Error serializing to JSON: {e}"),
            },
            // `PyUnicodeDecodeError::new_utf8`: the invalid sequence, or the rest of the input
            // where it ends inside one; Python names a single byte by its value.
            FloatMode::PythonJson => {
                let start = e.valid_up_to();
                let length = e
                    .error_len()
                    .unwrap_or_else(|| bytes.len().saturating_sub(start));
                let message = match bytes.get(start) {
                    Some(byte) if length <= 1 => format!(
                        "'utf-8' codec can't decode byte 0x{byte:02x} in position {start}: invalid utf-8"
                    ),
                    _ => format!(
                        "'utf-8' codec can't decode bytes in position {start}-{}: invalid utf-8",
                        start + length - 1
                    ),
                };
                SerializationError {
                    class: "UnicodeDecodeError",
                    message,
                }
            }
        })
}

/// The check of a union's choice (`SerCheck`): outside a union none; inside, a value of
/// another type fails the choice (`warn_fallback_py`, `None` excepted), as does any error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SerCheck {
    /// Outside a union: a value of another type falls back to inference.
    None,
    /// The first pass of a union: the type itself.
    Strict,
    /// The second pass, where a choice asks for it: a subclass too.
    Lax,
}

/// What the JSON key of a dict writes and in which mode.
#[derive(Clone, Copy)]
struct KeyContext<'a> {
    mode: FloatMode,
    options: &'a DumpOptions,
    inf_nan: InfNan,
}

/// The `PydanticSerializationUnexpectedValue` that fails a union's choice.
fn unexpected_value() -> SerializationError {
    SerializationError {
        class: "PydanticSerializationUnexpectedValue",
        message: String::new(),
    }
}

/// The key of a dict in JSON as the serializer of `slot` writes it (`json_key`): the
/// serializer of the declared type at every position, inside `Optional`, `Annotated`, unions
/// and tuples; inference ([`infer_key`]) where the slot has none or the key is of another
/// type. A typed float key is its `str` (`'inf'`), a serializer function's result is written
/// by inference, a slot of a list, set, frozenset or dict refuses `None` (`TypeError`).
/// Recursion follows the declared type only; inference walks nested tuples without it.
fn json_key(
    key: &Value,
    slot: Option<&Type>,
    check: SerCheck,
    context: KeyContext<'_>,
) -> Result<String, SerializationError> {
    let Some(annotation) = slot else {
        return infer_key(key, context);
    };
    let fallback = || {
        if check != SerCheck::None && !matches!(key, Value::None) {
            Err(unexpected_value())
        } else {
            infer_key(key, context)
        }
    };
    match annotation {
        Type::TypeVar(variable) if !variable.constraints.is_empty() => {
            union_key(key, &variable.constraints, check, context)
        }
        Type::Any | Type::TypeVar(_) => infer_key(key, context),
        Type::Annotated(inner, _) | Type::Bare(inner) => json_key(key, Some(inner), check, context),
        Type::Optional(_) if matches!(key, Value::None) => Ok("None".into()),
        Type::Optional(inner) => json_key(key, Some(inner), check, context),
        Type::Union(choices) => union_key(key, choices, check, context),
        Type::Ext(ext) if ext.serializer().is_some() => {
            match ext_serialized(key, Some(annotation), SerMode::Json, Some(context.mode)) {
                Some(result) => infer_key(&result?, context),
                None => infer_key(key, context),
            }
        }
        Type::None => match key {
            Value::None => Ok("None".into()),
            _ => fallback(),
        },
        // `is_type` accepts a subclass of `int` (a bool, a member of an int enum) and writes
        // its `str`: `"True"`, `"2"` for an `IntEnum`, `"Rank.LOW"` for an `int, Enum`.
        Type::Int => match key {
            Value::Int(_) | Value::Bool(_) => Ok(key.str()),
            Value::Enum(member) if member.class.kind.is_int() => Ok(key.str()),
            _ => fallback(),
        },
        // `ObType::Float` takes an int as a subclass (pydantic-core #866), and so every
        // subclass of `int`.
        Type::Float => match key {
            Value::Float(_) | Value::Int(_) | Value::Bool(_) => Ok(key.str()),
            Value::Enum(member) if member.class.kind.is_int() => Ok(key.str()),
            _ => fallback(),
        },
        Type::Bool | Type::StrictBool => match key {
            Value::Bool(b) => Ok(if *b { "true" } else { "false" }.into()),
            _ => fallback(),
        },
        Type::Str => match key.as_str_like() {
            Some(text) => Ok(text.to_owned()),
            None => fallback(),
        },
        Type::Bytes => match key {
            Value::Bytes(bytes) => bytes_json(bytes, context.mode),
            _ => fallback(),
        },
        Type::Tuple(types) => match key {
            Value::Tuple(items) if check == SerCheck::Strict && items.len() != types.len() => {
                Err(unexpected_value())
            }
            Value::Tuple(items) => tuple_key(items, annotation, check, context),
            _ => fallback(),
        },
        Type::TupleOf(_) => match key {
            Value::Tuple(items) => tuple_key(items, annotation, check, context),
            _ => fallback(),
        },
        // `invalid_as_json_key`.
        Type::List(_) | Type::Set(_) | Type::FrozenSet(_) | Type::Dict(..) => match key {
            Value::None => {
                let expected = match annotation {
                    Type::List(_) => "list",
                    Type::Set(_) => "set",
                    Type::FrozenSet(_) => "frozenset",
                    _ => "dict",
                };
                Err(raised(
                    PyErrorValue {
                        class: "TypeError".into(),
                        message: format!("`{expected}` not valid as object key"),
                    },
                    Some(context.mode),
                ))
            }
            _ => fallback(),
        },
        // `allow_value`: the class itself in a union's first pass, a subclass in the second.
        Type::Model(class) => match key {
            Value::Model(model)
                if (check == SerCheck::Strict && Arc::ptr_eq(&model.class, class))
                    || (check != SerCheck::Strict && model.class.inherits(class)) =>
            {
                infer_key(key, context)
            }
            _ => fallback(),
        },
        Type::Enum(class) => match key {
            Value::Enum(member) if Arc::ptr_eq(&member.class, class) => {
                infer_key(member.value(), context)
            }
            _ => fallback(),
        },
        Type::Literal(values) if literal_takes(values, key) => infer_key(key, context),
        Type::Literal(_) => fallback(),
        _ => infer_key(key, context),
    }
}

/// The key of a tuple under a tuple serializer: the key of each item under the serializer
/// of its position (the variadic one repeated, inference past the positions), joined by `,`
/// (`KeyBuilder`).
fn tuple_key(
    items: &[Value],
    annotation: &Type,
    check: SerCheck,
    context: KeyContext<'_>,
) -> Result<String, SerializationError> {
    let mut parts = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        parts.push(json_key(
            item,
            item_slot(Some(annotation), index),
            check,
            context,
        )?);
    }
    Ok(parts.join(","))
}

/// The key of a union: its first choice that writes the key in the check of the union
/// (`SerCheck::Strict` at the top), then, at the top and only where a choice asks for it,
/// the first in `SerCheck::Lax`; a nested union whose choices all fail fails the outer
/// choice; else inference.
fn union_key(
    key: &Value,
    choices: &[Type],
    check: SerCheck,
    context: KeyContext<'_>,
) -> Result<String, SerializationError> {
    let first = if check == SerCheck::None {
        SerCheck::Strict
    } else {
        check
    };
    for choice in choices {
        if let Ok(text) = json_key(key, Some(choice), first, context) {
            return Ok(text);
        }
    }
    if check != SerCheck::None {
        return Err(unexpected_value());
    }
    if choices.iter().any(retries_lax) {
        for choice in choices {
            if let Ok(text) = json_key(key, Some(choice), SerCheck::Lax, context) {
                return Ok(text);
            }
        }
    }
    infer_key(key, context)
}

/// The key of a dict by inference (`infer_json_key_known`): `None`, `true` and `false`, an
/// int and a str as they are, a float as its `str` or `None` where it is not finite and
/// `ser_json_inf_nan` is `null`, bytes by `ser_json_bytes`, an enum member by its value, a
/// tuple as the keys of its items joined by `,`, a model by its `str` once it is hashable, an
/// extension value by its JSON text (an unknown type as an error); a list, set, frozenset or
/// dict is a `TypeError`. Nested tuples are walked with a stack of their own, not by
/// recursion, so that a key of any depth is written.
fn infer_key(key: &Value, context: KeyContext<'_>) -> Result<String, SerializationError> {
    let mut output = String::new();
    // The tuples being written, each with whether its next item is its first.
    let mut open: Vec<(std::slice::Iter<'_, Value>, bool)> = Vec::new();
    let mut next = Some(key);
    loop {
        if let Some(mut value) = next.take() {
            while let Value::Enum(member) = value {
                value = member.value();
            }
            match value {
                Value::Tuple(items) => open.push((items.iter(), true)),
                leaf => output.push_str(&infer_key_leaf(leaf, context)?),
            }
        }
        let Some((items, first)) = open.last_mut() else {
            return Ok(output);
        };
        match items.next() {
            Some(item) => {
                if !*first {
                    output.push(',');
                }
                *first = false;
                next = Some(item);
            }
            None => {
                open.pop();
            }
        }
    }
}

/// The key of a value that is no tuple and no enum member, by inference (see
/// [`infer_key`]). An error of a key is an exception inside `model_dump_json`, so it is
/// wrapped in "Error serializing to JSON" there, the unknown type's as well.
fn infer_key_leaf(key: &Value, context: KeyContext<'_>) -> Result<String, SerializationError> {
    let unknown =
        |text: String, class_repr: &str| match unknown_json(text, class_repr, context.options) {
            Ok(JsonOut::Str(text)) => Ok(text),
            Ok(_) => Ok(key.str()),
            Err(error) => Err(raised(
                PyErrorValue {
                    class: error.class.into(),
                    message: error.message,
                },
                Some(context.mode),
            )),
        };
    let type_error = |message: String| {
        raised(
            PyErrorValue {
                class: "TypeError".into(),
                message,
            },
            Some(context.mode),
        )
    };
    Ok(match key {
        Value::None => "None".into(),
        Value::Bool(true) => "true".into(),
        Value::Bool(false) => "false".into(),
        Value::Int(int) => int.to_string(),
        Value::Float(float) if !float.is_finite() && context.inf_nan == InfNan::Null => {
            "None".into()
        }
        Value::Float(_) => key.str(),
        Value::Str(text) => text.clone(),
        Value::Bytes(bytes) => bytes_json(bytes, context.mode)?,
        Value::List(_) | Value::Set(_) | Value::FrozenSet(_) | Value::Dict(_) => {
            return Err(type_error(format!(
                "`{}` not valid as object key",
                key.type_name()
            )));
        }
        // `key.hash()?`, then `str`.
        Value::Model(_) => match unhashable_type(key) {
            Some(type_name) => return Err(type_error(format!("unhashable type: '{type_name}'"))),
            None => key.str(),
        },
        Value::Ext(ext) => match ext
            .0
            .try_json_str()
            .map_err(|error| raised(error, Some(context.mode)))?
        {
            Some(text) => text,
            None => unknown(ext.0.str(), &ext.0.class_repr())?,
        },
        Value::Exception(error) => unknown(error.message.clone(), &key.class_repr())?,
        other => other.str(),
    })
}

fn to_json(
    value: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
    mode: FloatMode,
    slot: Option<&Type>,
    guard: Guard<'_>,
) -> Result<JsonOut, SerializationError> {
    let take = take(
        value,
        slot,
        guard.shared,
        SerMode::Json,
        Rules::new(include, exclude),
    );
    let inner = match guard.enter(&take) {
        Ok(inner) => inner,
        // `on_recursion_error` of `infer_serialize_known`.
        Err(Exceeded::Inferred) if options.serialize_unknown && mode == FloatMode::Serde => {
            return Ok(JsonOut::Str("...".into()));
        }
        Err(_) => return Err(depth_error(Some(mode))),
    };
    let annotation = take.annotation();
    if let Some(output) = ext_serialized(value, annotation, SerMode::Json, Some(mode)) {
        return to_json(&output?, include, exclude, options, mode, None, inner);
    }
    // `SequenceFilter`: a list or tuple filters its items by index, the rules' negative
    // indices resolved against its length; a set filters none, and passes its rules on to
    // its items where it is typed (`SetSerializer`) and none where inferred (`serialize_seq`).
    let items = |items: &[Value], indexed: bool| -> Result<JsonOut, SerializationError> {
        let (include, exclude) = if indexed {
            (
                resolve_indices(include, items.len()),
                resolve_indices(exclude, items.len()),
            )
        } else if annotation.is_some() {
            (include.cloned(), exclude.cloned())
        } else {
            (None, None)
        };
        let mut output = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
            let filters = if indexed {
                key_filter(&key, include.as_ref(), exclude.as_ref())
                    .map_err(|error| raised(error, Some(mode)))?
            } else {
                Some((include.clone(), exclude.clone()))
            };
            if let Some((next_include, next_exclude)) = filters {
                output.push(to_json(
                    item,
                    next_include.as_ref(),
                    next_exclude.as_ref(),
                    options,
                    mode,
                    item_slot(annotation, index),
                    inner,
                )?);
            }
        }
        Ok(JsonOut::Array(output))
    };
    Ok(match value {
        Value::None => JsonOut::Null,
        Value::Bool(b) => JsonOut::Bool(*b),
        Value::Int(int) => JsonOut::Int(int.clone()),
        Value::Float(float) if !float.is_finite() => {
            let inf_nan = if annotation.is_some() {
                guard.typed_inf_nan
            } else {
                guard.inf_nan
            };
            match (mode, inf_nan) {
                // Inference in mode json writes None for "null" (`infer.rs`); the float
                // serializer keeps the float in mode json.
                (FloatMode::PythonJson, InfNan::Null) if annotation.is_none() => JsonOut::Null,
                (FloatMode::PythonJson, _) | (FloatMode::Serde, InfNan::Constants) => {
                    JsonOut::Float(*float)
                }
                // `serialize_f64`.
                (FloatMode::Serde, InfNan::Null) => JsonOut::Null,
                (FloatMode::Serde, InfNan::Strings) => {
                    JsonOut::Str(float_json(*float, NanMode::Constants))
                }
            }
        }
        Value::Float(float) => JsonOut::Float(*float),
        Value::Str(text) => JsonOut::Str(text.clone()),
        Value::Bytes(bytes) => JsonOut::Str(bytes_json(bytes, mode)?),
        Value::List(list) | Value::Tuple(list) => items(list, true)?,
        Value::Set(set) | Value::FrozenSet(set) => items(set, false)?,
        Value::Dict(dict) => {
            let mut output: Vec<(String, JsonOut)> = Vec::new();
            for (key, item) in dict.iter() {
                let Some((next_include, next_exclude)) =
                    key_filter(key, include, exclude).map_err(|error| raised(error, Some(mode)))?
                else {
                    continue;
                };
                let context = KeyContext {
                    mode,
                    options,
                    inf_nan: guard.inf_nan,
                };
                output.push((
                    json_key(key, key_slot(annotation), SerCheck::None, context)?,
                    to_json(
                        item,
                        next_include.as_ref(),
                        next_exclude.as_ref(),
                        options,
                        mode,
                        item_slot(annotation, 0),
                        inner,
                    )?,
                ));
            }
            JsonOut::Object(output)
        }
        // Inference dumps the value of a member by inference again, one level deeper; the
        // enum serializer writes it unguarded.
        Value::Enum(member) => {
            let member_guard = if annotation.is_some() {
                Guard { depth: 0, ..guard }
            } else {
                inner
            };
            to_json(
                member.value(),
                include,
                exclude,
                options,
                mode,
                None,
                member_guard,
            )?
        }
        Value::Model(model) => {
            // Inference dumps a model with the serializer of its own class and its config
            // (`call_pydantic_serializer`), also inside `to_jsonable_python`; a typed model
            // keeps the config of inference and builds its floats with its own.
            let class = match annotation {
                Some(Type::Model(class)) => class,
                _ => &model.class,
            };
            let own;
            let class_inf_nan = class.config.ser_json_inf_nan;
            let inner = if annotation.is_some() {
                Guard {
                    typed_inf_nan: class_inf_nan,
                    ..inner
                }
            } else {
                own = shared_models(&model.class);
                Guard {
                    shared: &own,
                    inf_nan: class_inf_nan,
                    typed_inf_nan: class_inf_nan,
                    ..inner
                }
            };
            if class.root {
                let root = model.dict.first().map_or(&Value::None, |(_, v)| v);
                let root_slot = class.fields.first().map(|f| &f.annotation);
                // What `typed_floats` returns is released without recursion.
                let root = Releasing::new(match root_slot {
                    Some(root_type) => {
                        typed_floats(root, root_type, mode, Rules::new(include, exclude))?
                    }
                    None => root.clone(),
                });
                return to_json(
                    root.get(),
                    include,
                    exclude,
                    options,
                    mode,
                    root_slot,
                    inner,
                );
            }
            let nested_options = nested(options);
            let mut output = Vec::new();
            model_entries(
                model,
                class,
                include,
                exclude,
                options,
                &|error| raised(error, Some(mode)),
                &mut |mut entry| {
                    let typed = match &entry.annotation {
                        Some(annotation) => Some(Releasing::new(typed_floats(
                            &entry.value,
                            annotation,
                            mode,
                            Rules::new(entry.include.as_ref(), entry.exclude.as_ref()),
                        )?)),
                        None => None,
                    };
                    let value = typed.as_ref().map_or(&*entry.value, Releasing::get);
                    output.push((
                        std::mem::take(&mut entry.key),
                        to_json(
                            value,
                            entry.include.as_ref(),
                            entry.exclude.as_ref(),
                            &nested_options,
                            mode,
                            entry.annotation.as_ref(),
                            inner,
                        )?,
                    ));
                    Ok(())
                },
            )?;
            JsonOut::Object(output)
        }
        value @ Value::Exception(error) => {
            unknown_json(error.message.clone(), &value.class_repr(), options)?
        }
        Value::Ext(ext) => match ext
            .0
            .try_json_str()
            .map_err(|error| raised(error, Some(mode)))?
        {
            Some(text) => JsonOut::Str(text),
            None => unknown_json(ext.0.str(), &ext.0.class_repr(), options)?,
        },
    })
}
