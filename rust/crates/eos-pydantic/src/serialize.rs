//! `model_dump` and `model_dump_json` of pydantic-core 2.50.5 (`src/serializers/`).
//!
//! The fields of a model dump in the order of `__dict__`, then the extra, then the computed
//! fields (`fields.rs`); `include` and `exclude` filter by key and index (`filter.rs`); every
//! other value dumps by pydantic-core's inference (`infer.rs`), which gives the same output as
//! the typed serializers for the values validation produces.

use crate::json::{JsonOut, NanMode, write_json};
use crate::schema::Default;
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
        "PydanticSerializationError"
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
        let value = match class
            .field_serializers
            .iter()
            .find(|s| s.fields.iter().any(|f| f == key || f == "*"))
        {
            Some(serializer) => (serializer.func)(model, value),
            None => value.clone(),
        };
        entries.push(Entry {
            key: serialized_key,
            value,
            include: next_include,
            exclude: next_exclude,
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
    to_json(value, None, None, &options)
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
            message: format!("Unable to serialize unknown type: {class_repr}"),
        })
    }
}

fn bytes_json(bytes: &[u8]) -> Result<String, SerializationError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|e| SerializationError {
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
                    to_json(item, next_include.as_ref(), next_exclude.as_ref(), options)?,
                ));
            }
            JsonOut::Object(output)
        }
        Value::Enum(member) => to_json(member.value(), include, exclude, options)?,
        Value::Model(model) => {
            if model.class.root {
                let root = model.dict.first().map_or(Value::None, |(_, v)| v.clone());
                return to_json(&root, include, exclude, options);
            }
            let nested_options = nested(options);
            let mut output = Vec::new();
            for entry in model_entries(model, include, exclude, options) {
                output.push((
                    entry.key,
                    to_json(
                        &entry.value,
                        entry.include.as_ref(),
                        entry.exclude.as_ref(),
                        &nested_options,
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
