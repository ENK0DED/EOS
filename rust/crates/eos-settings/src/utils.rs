//! `pydantic_settings/sources/utils.py`: what the sources ask of an annotation (is it
//! complex, a union, strict), the alias names of a field, and the parsing of environment
//! variables. Python inspects `typing` objects; here the annotation is a
//! [`eos_pydantic::schema::Type`] as the model declares it.

use std::sync::Arc;

use eos_pydantic::schema::{Config, Field, Meta, ModelClass, ModelField, Type};
use eos_pydantic::value::{EnumKind, Value};

use crate::exceptions::PyError;

/// A `FieldInfo` as pydantic builds it from an annotation: the annotation without its
/// outer `Annotated`, whose metadata joins that of `Field(...)`.
#[derive(Clone)]
pub struct FieldInfo {
    /// `field.annotation`.
    pub annotation: Type,
    /// `field.metadata` (`Strict` of `StrictBool` included).
    pub metadata: Vec<Meta>,
    /// The `Field(...)` of the declaration: default, aliases, discriminator.
    pub field: Field,
}

impl FieldInfo {
    /// Returns the `FieldInfo` of a declared field.
    #[must_use]
    pub fn of(field: &ModelField) -> Self {
        let mut metadata = field.field.metadata.clone();
        let mut annotation = field.annotation.clone();
        loop {
            match annotation {
                Type::Annotated(inner, meta) => {
                    metadata.extend(meta);
                    annotation = *inner;
                }
                Type::StrictBool => {
                    metadata.push(Meta::Strict(true));
                    annotation = Type::Bool;
                }
                other => {
                    annotation = other;
                    break;
                }
            }
        }
        Self {
            annotation,
            metadata,
            field: field.field.clone(),
        }
    }

    /// `field_info.validation_alias`: `Field(alias=...)` sets it when it is not given.
    #[must_use]
    pub fn validation_alias(&self) -> Vec<String> {
        if self.field.validation_alias.is_empty() {
            self.field.alias.iter().cloned().collect()
        } else {
            self.field.validation_alias.clone()
        }
    }

    /// Whether `field_info.validation_alias` is true in a truth test: not `None` and not
    /// the empty `str` (`Field(alias="")`, `validation_alias=""`). `eos-pydantic` holds one
    /// alias as a list of one name, so `AliasChoices("")` reads as the empty `str` too.
    #[must_use]
    pub fn validation_alias_is_true(&self) -> bool {
        is_true(&self.validation_alias())
    }

    /// `any((field_info.alias, field_info.validation_alias))`.
    #[must_use]
    pub fn any_alias_is_true(&self) -> bool {
        self.field
            .alias
            .as_deref()
            .is_some_and(|alias| !alias.is_empty())
            || is_true(&self.field.validation_alias)
    }
}

/// The truth of a validation alias as `eos-pydantic` holds it.
fn is_true(aliases: &[String]) -> bool {
    match aliases {
        [] => false,
        [only] => !only.is_empty(),
        _ => true,
    }
}

/// `_strip_annotated(annotation)`.
#[must_use]
pub fn strip_annotated(annotation: &Type) -> &Type {
    match annotation {
        Type::Annotated(inner, _) => inner,
        Type::StrictBool => &Type::Bool,
        other => other,
    }
}

/// `is_union_origin(get_origin(annotation))`.
#[must_use]
pub fn is_union(annotation: &Type) -> bool {
    matches!(annotation, Type::Optional(_) | Type::Union(_))
}

/// `get_args(annotation)` of a union, nested unions flattened as `typing` does.
#[must_use]
pub fn union_args(annotation: &Type) -> Vec<Type> {
    let mut args: Vec<Type> = Vec::new();
    let mut push = |arg: Type| {
        if !args.iter().any(|a| a.text() == arg.text()) {
            args.push(arg);
        }
    };
    match annotation {
        Type::Optional(inner) => {
            if is_union(inner) {
                for arg in union_args(inner) {
                    push(arg);
                }
            } else {
                push((**inner).clone());
            }
            push(Type::None);
        }
        Type::Union(members) => {
            for member in members {
                if is_union(member) {
                    for arg in union_args(member) {
                        push(arg);
                    }
                } else {
                    push(member.clone());
                }
            }
        }
        _ => {}
    }
    args
}

/// The arguments of `get_args(annotation)` that are types (metadata, literal values and
/// `...` are not; every function that walks them ends at such an argument).
#[must_use]
pub fn type_args(annotation: &Type) -> Vec<Type> {
    match annotation {
        Type::Optional(_) | Type::Union(_) => union_args(annotation),
        Type::List(inner) | Type::Set(inner) | Type::TupleOf(inner) => vec![(**inner).clone()],
        Type::Tuple(items) => items.clone(),
        Type::Dict(key, value) => vec![(**key).clone(), (**value).clone()],
        Type::Annotated(inner, _) => vec![(**inner).clone()],
        Type::StrictBool => vec![Type::Bool],
        _ => Vec::new(),
    }
}

/// `_annotation_is_complex(annotation, metadata)`.
#[must_use]
pub fn annotation_is_complex(annotation: &Type, metadata: &[Meta]) -> bool {
    let _ = metadata; // `Json` metadata, the only one that counts, has no declaration here.
    let annotation = match annotation {
        Type::Model(class) if class.root => root_annotation(class),
        other => other.clone(),
    };
    match &annotation {
        Type::Annotated(inner, meta) => annotation_is_complex(inner, meta),
        Type::StrictBool => false,
        Type::Model(_)
        | Type::List(_)
        | Type::Tuple(_)
        | Type::TupleOf(_)
        | Type::Set(_)
        | Type::Dict(_, _) => true,
        _ => false,
    }
}

/// The annotation of the `root` field of a `RootModel`.
fn root_annotation(class: &Arc<ModelClass>) -> Type {
    class
        .fields
        .first()
        .map_or(Type::Any, |root| FieldInfo::of(root).annotation)
}

/// `_union_is_complex(annotation, metadata)`.
#[must_use]
pub fn union_is_complex(annotation: &Type, metadata: &[Meta]) -> bool {
    for arg in union_args(annotation) {
        if annotation_is_complex(&arg, metadata) {
            return true;
        }
        let mut inner = &arg;
        while let Type::Annotated(next, _) = inner {
            inner = next;
        }
        if is_union(inner) && union_is_complex(inner, metadata) {
            return true;
        }
    }
    false
}

/// `_union_has_strict_types(annotation)`.
#[must_use]
pub fn union_has_strict_types(annotation: &Type) -> bool {
    union_args(annotation).iter().any(|arg| match arg {
        Type::StrictBool => true,
        Type::Annotated(_, meta) => meta.iter().any(|m| matches!(m, Meta::Strict(_))),
        _ => false,
    })
}

/// `_literal_has_numeric_enum(annotation)`: a `Literal` of members of an int enum.
#[must_use]
pub fn literal_has_numeric_enum(annotation: &Type) -> bool {
    match annotation {
        Type::Literal(values) => values
            .iter()
            .any(|v| matches!(v, Value::Enum(m) if m.class.kind == EnumKind::IntMixin)),
        Type::Annotated(inner, _) => literal_has_numeric_enum(inner),
        Type::Optional(_) | Type::Union(_) => {
            union_args(annotation).iter().any(literal_has_numeric_enum)
        }
        _ => false,
    }
}

/// `_annotation_enum_name_to_val(annotation, name)`: the member of an enum in the
/// annotation that has the name, `None` if there is none.
#[must_use]
pub fn annotation_enum_name_to_val(annotation: &Type, name: &Value) -> Option<Value> {
    if let Type::Enum(class) = annotation
        && let Some(name) = name.as_str_like()
        && class.members.iter().any(|(n, _)| n == name)
    {
        return Some(class.member(name));
    }
    type_args(annotation)
        .iter()
        .find_map(|arg| annotation_enum_name_to_val(arg, name))
}

/// `_get_alias_names(field_name, field_info, case_sensitive=..., populate_by_name=...,
/// validate_by_alias=...)`: the names that populate a field, the key sources pass the value
/// under first, and whether only alias paths name it (never here: there are no alias paths).
#[must_use]
pub fn get_alias_names(
    field_name: &str,
    field: &FieldInfo,
    case_sensitive: bool,
    populate_by_name: bool,
    validate_by_alias: bool,
) -> Vec<String> {
    let aliases = field.validation_alias();
    let mut names: Vec<String> = Vec::new();
    if !validate_by_alias || !field.any_alias_is_true() {
        names.push(field_name.to_owned());
    } else {
        names.extend(aliases);
        if populate_by_name && !names.iter().any(|n| n == field_name) {
            names.push(field_name.to_owned());
        }
    }
    if !case_sensitive {
        names = names.iter().map(|n| eos_time::pystr::lower(n)).collect();
    }
    let mut unique: Vec<String> = Vec::new();
    for name in names {
        if !unique.contains(&name) {
            unique.push(name);
        }
    }
    unique
}

/// `_validate_by_name_enabled(config)`: `validate_by_name`, else `populate_by_name` (the
/// port has no `validate_by_alias=False`, so the last fallback is `False`).
#[must_use]
pub fn validate_by_name_enabled(config: &Config) -> bool {
    config.populate_by_name
}

/// A value of the environment: a `str`, or an `EnvNoneType`, the `str` subclass that marks
/// the value `env_parse_none_str` as `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvValue {
    /// The text.
    pub text: String,
    /// Whether it is an `EnvNoneType`.
    pub none: bool,
}

/// `parse_env_vars(env_vars, case_sensitive, ignore_empty, parse_none_str)`: the names
/// lowered unless case-sensitive (a later variable that lowers to the same name keeps the
/// place of the first and takes its value), empty values left out with `ignore_empty`.
#[must_use]
pub fn parse_env_vars(
    env_vars: &[(String, String)],
    case_sensitive: bool,
    ignore_empty: bool,
    parse_none_str: Option<&str>,
) -> Vec<(String, EnvValue)> {
    let mut parsed: Vec<(String, EnvValue)> = Vec::new();
    for (key, value) in env_vars {
        if ignore_empty && value.is_empty() {
            continue;
        }
        let key = if case_sensitive {
            key.clone()
        } else {
            eos_time::pystr::lower(key)
        };
        let value = EnvValue {
            text: value.clone(),
            none: parse_none_str == Some(value.as_str()),
        };
        match parsed.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => parsed.push((key, value)),
        }
    }
    parsed
}

/// `key.lower()` of a dict key that may not be a `str`.
///
/// # Errors
///
/// `AttributeError: '<type>' object has no attribute 'lower'`.
pub fn lower_key(key: &Value) -> Result<String, PyError> {
    match key {
        Value::Str(text) => Ok(eos_time::pystr::lower(text)),
        other => Err(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'lower'", other.type_name()),
        )),
    }
}
