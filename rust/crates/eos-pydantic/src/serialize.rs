//! `model_dump` and `model_dump_json` of pydantic-core 2.50.5 (`src/serializers/`).
//!
//! The fields of a model dump in the order of `__dict__`, then the extra, then the computed
//! fields (`fields.rs`); `include` and `exclude` filter by key and index (`filter.rs`); every
//! other value dumps by pydantic-core's inference (`infer.rs`), which gives the same output as
//! the typed serializers for the values validation produces. The one exception is followed
//! through the field types: an exact `int` (an unvalidated default) where the type says
//! `float` is written as a float in JSON (`FloatSerializer`, see [`typed_floats`]).

use std::sync::Arc;

use crate::json::{JsonOut, NanMode, write_json};
use crate::schema::{Default, Type};
use crate::value::{Dict, Int, ModelInstance, Value, py_eq, py_set};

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
#[must_use]
pub fn model_dump(instance: &Value, options: &DumpOptions) -> Value {
    to_python(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
    )
}

/// `instance.model_dump(mode="json", ...)`: the JSON value as Python objects.
///
/// # Errors
///
/// Bytes that are not UTF-8.
pub fn model_dump_json_mode(
    instance: &Value,
    options: &DumpOptions,
) -> Result<Value, SerializationError> {
    let json = to_json(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::PythonJson,
    )?;
    Ok(json_to_python(json))
}

/// `instance.model_dump_json(indent=indent, ...)`.
///
/// # Errors
///
/// Bytes that are not UTF-8.
pub fn model_dump_json(
    instance: &Value,
    options: &DumpOptions,
    indent: Option<usize>,
) -> Result<String, SerializationError> {
    let json = to_json(
        instance,
        options.include.as_ref(),
        options.exclude.as_ref(),
        options,
        FloatMode::Serde,
    )?;
    Ok(write_json(&json, indent, NanMode::Null))
}

fn json_to_python(json: JsonOut) -> Value {
    match json {
        JsonOut::Null => Value::None,
        JsonOut::Bool(b) => Value::Bool(b),
        JsonOut::Int(int) => Value::Int(int),
        JsonOut::Float(float) if !float.is_finite() => Value::None,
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
// Filters
// --------------------------------------------------------------------------------------

/// `is_ellipsis_like`: `...` or `True`.
fn is_all(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

fn filter_contains(filter: &Value, key: &Value) -> Option<bool> {
    match filter {
        Value::Set(items) | Value::FrozenSet(items) => Some(
            items
                .iter()
                .any(|item| py_eq(item, key) || matches!(item, Value::Str(s) if s == "__all__")),
        ),
        _ => None,
    }
}

/// `SchemaFilter.filter` without schema-level filters: `None` to omit the key, else the
/// include and exclude of its value.
fn key_filter(
    key: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
) -> Option<(Option<Value>, Option<Value>)> {
    let mut next_exclude = None;
    if let Some(exclude) = exclude {
        match exclude {
            Value::None => {}
            Value::Dict(dict) => {
                if let Some(value) = dict.get(key).or_else(|| dict.get_str("__all__")) {
                    if is_all(value) {
                        return None;
                    }
                    next_exclude = Some(value.clone());
                }
            }
            other => {
                if filter_contains(other, key) == Some(true) {
                    return None;
                }
            }
        }
    }
    if let Some(include) = include {
        match include {
            Value::None => {}
            Value::Dict(dict) => {
                return match dict.get(key).or_else(|| dict.get_str("__all__")) {
                    Some(value) if is_all(value) => Some((None, next_exclude)),
                    Some(value) => Some((Some(value.clone()), next_exclude)),
                    None => None,
                };
            }
            other => {
                return if filter_contains(other, key) == Some(true) {
                    Some((None, next_exclude))
                } else {
                    None
                };
            }
        }
    }
    Some((None, next_exclude))
}

// --------------------------------------------------------------------------------------
// Models
// --------------------------------------------------------------------------------------

/// One entry of a model's dump: key, value to dump, its filters, and whether it is the
/// output of a field serializer (dumped by inference).
struct Entry {
    key: String,
    value: Value,
    include: Option<Value>,
    exclude: Option<Value>,
    /// The type whose serializer pydantic-core uses: the field's annotation, the return type
    /// of a computed field; `None` after a field serializer and for an extra.
    annotation: Option<Type>,
}

/// `retry_with_lax_check` of a union choice: true for a model, and a union holding one.
fn retries_lax(annotation: &Type) -> bool {
    match annotation {
        Type::Model(_) => true,
        Type::Annotated(inner, _) => retries_lax(inner),
        Type::Union(choices) => choices.iter().any(retries_lax),
        _ => false,
    }
}

/// Whether the serializer of `annotation` takes `value` without falling back to inference:
/// `lax` lets an exact `int` pass for a `float` (`IsType::Subclass`).
fn serializes(value: &Value, annotation: &Type, lax: bool) -> bool {
    let all = |items: &[Value], inner: &Type| items.iter().all(|item| serializes(item, inner, lax));
    match (annotation, value) {
        (Type::Any, _)
        | (Type::None, Value::None)
        | (Type::Bool | Type::StrictBool, Value::Bool(_))
        | (Type::Int, Value::Int(_))
        | (Type::Float, Value::Float(_))
        | (Type::Str, Value::Str(_))
        | (Type::Bytes, Value::Bytes(_)) => true,
        (Type::Float, Value::Int(_)) => lax,
        (Type::Annotated(inner, _), _) => serializes(value, inner, lax),
        (Type::Optional(inner), _) => matches!(value, Value::None) || serializes(value, inner, lax),
        (Type::Union(choices), _) => choices.iter().any(|choice| serializes(value, choice, lax)),
        (Type::List(inner), Value::List(items))
        | (Type::TupleOf(inner), Value::Tuple(items))
        | (Type::Set(inner), Value::Set(items)) => all(items, inner),
        (Type::Tuple(types), Value::Tuple(items)) => {
            types.len() == items.len()
                && items
                    .iter()
                    .zip(types)
                    .all(|(item, item_type)| serializes(item, item_type, lax))
        }
        (Type::Dict(key, inner), Value::Dict(dict)) => dict
            .iter()
            .all(|(k, v)| serializes(k, key, lax) && serializes(v, inner, lax)),
        (Type::Literal(values), _) => values.iter().any(|v| py_eq(v, value)),
        (Type::Enum(class), Value::Enum(member)) => Arc::ptr_eq(&member.class, class),
        (Type::Model(class), Value::Model(model)) => Arc::ptr_eq(&model.class, class),
        _ => false,
    }
}

/// Which output of pydantic-core a JSON dump stands for: `model_dump_json` (serde) or
/// `model_dump(mode="json")` (`to_python` in JSON mode). Their float serializers differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FloatMode {
    /// `serde_serialize`: whatever `float(value)` takes is written as a float (an int, a
    /// bool); an int too large keeps its inferred form.
    Serde,
    /// `to_python` in JSON mode: an exact int becomes a float, or raises `OverflowError`
    /// when too large; a bool keeps its inferred form.
    PythonJson,
}

/// The value as the float serializers of its type write it (`FloatSerializer`): an
/// unvalidated default `18` of a `float` field dumps as `18.0`. A union serializes with its
/// first choice that takes the value exactly (`SerCheck::Strict`), else with its first choice
/// that takes it at all (`SerCheck::Lax`, where an int passes for a float) if one of its
/// choices is a model; otherwise the value keeps its inferred form.
///
/// # Errors
///
/// `OverflowError` of an int beyond `f64` in [`FloatMode::PythonJson`].
fn typed_floats(
    value: &Value,
    annotation: &Type,
    mode: FloatMode,
) -> Result<Value, SerializationError> {
    let each = |items: &[Value], inner: &Type| -> Result<Vec<Value>, SerializationError> {
        items
            .iter()
            .map(|item| typed_floats(item, inner, mode))
            .collect()
    };
    Ok(match (annotation, value) {
        (Type::Union(choices), _) => {
            // The lax pass runs only where a choice asks for it (`retry_with_lax_check`: a
            // model, or a union holding one).
            let choice = choices
                .iter()
                .find(|choice| serializes(value, choice, false))
                .or_else(|| {
                    choices
                        .iter()
                        .any(retries_lax)
                        .then(|| {
                            choices
                                .iter()
                                .find(|choice| serializes(value, choice, true))
                        })
                        .flatten()
                });
            match choice {
                Some(choice) => typed_floats(value, choice, mode)?,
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
        (Type::Float, Value::Bool(b)) if mode == FloatMode::Serde => {
            Value::Float(if *b { 1.0 } else { 0.0 })
        }
        (Type::Annotated(inner, _), _) => typed_floats(value, inner, mode)?,
        (Type::Optional(inner), _) if !matches!(value, Value::None) => {
            typed_floats(value, inner, mode)?
        }
        (Type::List(inner), Value::List(items)) => Value::List(each(items, inner)?),
        (Type::TupleOf(inner), Value::Tuple(items)) => Value::Tuple(each(items, inner)?),
        (Type::Tuple(types), Value::Tuple(items)) if types.len() == items.len() => Value::Tuple(
            items
                .iter()
                .zip(types)
                .map(|(item, item_type)| typed_floats(item, item_type, mode))
                .collect::<Result<_, _>>()?,
        ),
        (Type::Set(inner), Value::Set(items)) => Value::Set(each(items, inner)?),
        (Type::Dict(_, inner), Value::Dict(dict)) => {
            let mut output = Dict::new();
            for (key, item) in dict.iter() {
                output.insert(key.clone(), typed_floats(item, inner, mode)?);
            }
            Value::Dict(output)
        }
        _ => value.clone(),
    })
}

/// The entries of a model dump (`GeneralFieldsSerializer.serialize_iterators` and
/// `ComputedFields.serialize`).
fn model_entries(
    model: &ModelInstance,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
) -> Vec<Entry> {
    let class = &model.class;
    let mut entries = Vec::new();
    if class.root {
        // A root model dumps as its root.
        return entries;
    }
    for (key, value) in &model.dict {
        let Some(field) = class.field(key) else {
            continue;
        };
        if field.field.exclude {
            continue;
        }
        let key_value = Value::Str(key.clone());
        let Some((next_include, next_exclude)) = key_filter(&key_value, include, exclude) else {
            continue;
        };
        if options.exclude_unset && !model.fields_set.iter().any(|f| f == key) {
            continue;
        }
        if options.exclude_none && matches!(value, Value::None) {
            continue;
        }
        if options.exclude_defaults {
            let default = match &field.field.default {
                Default::Required => None,
                Default::Value(default) => Some(default.clone()),
                Default::Factory(factory, _) => Some(factory()),
            };
            if default.is_some_and(|d| py_eq(value, &d)) {
                continue;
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
        let (value, annotation) = match class
            .field_serializers
            .iter()
            .find(|s| s.fields.iter().any(|f| f == key || f == "*"))
        {
            Some(serializer) => ((serializer.func)(model, value), None),
            None => (value.clone(), Some(field.annotation.clone())),
        };
        entries.push(Entry {
            key: serialized_key,
            value,
            include: next_include,
            exclude: next_exclude,
            annotation,
        });
    }
    for (key, value) in model.extra.iter().flatten() {
        let key_value = Value::Str(key.clone());
        let Some((next_include, next_exclude)) = key_filter(&key_value, include, exclude) else {
            continue;
        };
        if options.exclude_none && matches!(value, Value::None) {
            continue;
        }
        entries.push(Entry {
            key: key.clone(),
            value: value.clone(),
            annotation: None,
            include: next_include,
            exclude: next_exclude,
        });
    }
    if !options.round_trip {
        for computed in &class.computed {
            let key_value = Value::Str(computed.name.clone());
            let Some((next_include, next_exclude)) = key_filter(&key_value, include, exclude)
            else {
                continue;
            };
            let value = (computed.func)(model);
            if options.exclude_none && matches!(value, Value::None) {
                continue;
            }
            entries.push(Entry {
                key: computed.name.clone(),
                value,
                include: next_include,
                exclude: next_exclude,
                annotation: Some(computed.return_type.clone()),
            });
        }
    }
    entries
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

fn to_python(
    value: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
) -> Value {
    let items = |items: &[Value]| -> Vec<Value> {
        items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
                let (next_include, next_exclude) = key_filter(&key, include, exclude)?;
                Some(to_python(
                    item,
                    next_include.as_ref(),
                    next_exclude.as_ref(),
                    options,
                ))
            })
            .collect()
    };
    match value {
        Value::Model(model) => {
            if model.class.root {
                let root = model.dict.first().map_or(Value::None, |(_, v)| v.clone());
                return to_python(&root, include, exclude, options);
            }
            let nested_options = nested(options);
            let mut dict = Dict::new();
            for entry in model_entries(model, include, exclude, options) {
                dict.insert(
                    Value::Str(entry.key),
                    to_python(
                        &entry.value,
                        entry.include.as_ref(),
                        entry.exclude.as_ref(),
                        &nested_options,
                    ),
                );
            }
            Value::Dict(dict)
        }
        Value::List(list) => Value::List(items(list)),
        Value::Tuple(tuple) => Value::Tuple(items(tuple)),
        Value::Set(set) => Value::Set(py_set(items(set))),
        Value::FrozenSet(set) => Value::FrozenSet(py_set(items(set))),
        Value::Dict(dict) => {
            let mut output = Dict::new();
            for (key, item) in dict.iter() {
                let Some((next_include, next_exclude)) = key_filter(key, include, exclude) else {
                    continue;
                };
                output.insert(
                    to_python(key, None, None, options),
                    to_python(item, next_include.as_ref(), next_exclude.as_ref(), options),
                );
            }
            Value::Dict(output)
        }
        other => other.clone(),
    }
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
    to_json(value, None, None, &options, FloatMode::Serde)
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

fn bytes_json(bytes: &[u8]) -> Result<String, SerializationError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|e| SerializationError {
            class: "PydanticSerializationError",
            message: format!("Error serializing to JSON: {e}"),
        })
}

/// The key of a dict in JSON (`infer_json_key`).
fn json_key(key: &Value) -> Result<String, SerializationError> {
    Ok(match key {
        Value::None => "None".into(),
        Value::Bool(true) => "true".into(),
        Value::Bool(false) => "false".into(),
        Value::Int(int) => int.to_string(),
        Value::Float(float) if !float.is_finite() => "None".into(),
        Value::Float(_) => key.str(),
        Value::Str(text) => text.clone(),
        Value::Bytes(bytes) => bytes_json(bytes)?,
        Value::Enum(member) => json_key(member.value())?,
        Value::Tuple(items) => items
            .iter()
            .map(json_key)
            .collect::<Result<Vec<_>, _>>()?
            .join(","),
        other => other.str(),
    })
}

fn to_json(
    value: &Value,
    include: Option<&Value>,
    exclude: Option<&Value>,
    options: &DumpOptions,
    mode: FloatMode,
) -> Result<JsonOut, SerializationError> {
    let items = |items: &[Value]| -> Result<JsonOut, SerializationError> {
        let mut output = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
            if let Some((next_include, next_exclude)) = key_filter(&key, include, exclude) {
                output.push(to_json(
                    item,
                    next_include.as_ref(),
                    next_exclude.as_ref(),
                    options,
                    mode,
                )?);
            }
        }
        Ok(JsonOut::Array(output))
    };
    Ok(match value {
        Value::None => JsonOut::Null,
        Value::Bool(b) => JsonOut::Bool(*b),
        Value::Int(int) => JsonOut::Int(int.clone()),
        Value::Float(float) => JsonOut::Float(*float),
        Value::Str(text) => JsonOut::Str(text.clone()),
        Value::Bytes(bytes) => JsonOut::Str(bytes_json(bytes)?),
        Value::List(list) | Value::Tuple(list) | Value::Set(list) | Value::FrozenSet(list) => {
            items(list)?
        }
        Value::Dict(dict) => {
            let mut output: Vec<(String, JsonOut)> = Vec::new();
            for (key, item) in dict.iter() {
                let Some((next_include, next_exclude)) = key_filter(key, include, exclude) else {
                    continue;
                };
                output.push((
                    json_key(key)?,
                    to_json(
                        item,
                        next_include.as_ref(),
                        next_exclude.as_ref(),
                        options,
                        mode,
                    )?,
                ));
            }
            JsonOut::Object(output)
        }
        Value::Enum(member) => to_json(member.value(), include, exclude, options, mode)?,
        Value::Model(model) => {
            if model.class.root {
                let root = model.dict.first().map_or(Value::None, |(_, v)| v.clone());
                let root = match model.class.fields.first() {
                    Some(field) => typed_floats(&root, &field.annotation, mode)?,
                    None => root,
                };
                return to_json(&root, include, exclude, options, mode);
            }
            let nested_options = nested(options);
            let mut output = Vec::new();
            for entry in model_entries(model, include, exclude, options) {
                let value = match &entry.annotation {
                    Some(annotation) => typed_floats(&entry.value, annotation, mode)?,
                    None => entry.value,
                };
                output.push((
                    entry.key,
                    to_json(
                        &value,
                        entry.include.as_ref(),
                        entry.exclude.as_ref(),
                        &nested_options,
                        mode,
                    )?,
                ));
            }
            JsonOut::Object(output)
        }
        Value::Exception(error) => unknown_json(
            error.message.clone(),
            &format!("<class '{}'>", error.class),
            options,
        )?,
        Value::Ext(ext) => match ext.0.json_str() {
            Some(text) => JsonOut::Str(text),
            None => unknown_json(ext.0.str(), &ext.0.class_repr(), options)?,
        },
    })
}
