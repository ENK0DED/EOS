//! `pydantic_settings/sources/base.py`: the sources of init values and of defaults, and the
//! deep update of pydantic (`pydantic/_internal/_utils.py:deep_update`) that merges them.

use std::sync::Arc;

use eos_pydantic::schema::{Default as FieldDefault, ModelClass};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::value::{Dict, Value, py_eq};

use crate::exceptions::Error;
use crate::utils::{FieldInfo, get_alias_names, lower_key, validate_by_name_enabled};

/// `deep_update(mapping, updating_mapping)`: a copy of `mapping` with the entries of the
/// update, dicts under the same key merged recursively.
#[must_use]
pub fn deep_update(mapping: &Dict, update: &Dict) -> Dict {
    let mut updated = mapping.clone();
    for (key, value) in update.iter() {
        let merged = match (updated.get(key), value) {
            (Some(Value::Dict(old)), Value::Dict(new)) => Value::Dict(deep_update(old, new)),
            _ => value.clone(),
        };
        updated.insert(key.clone(), merged);
    }
    updated
}

/// `TypeAdapter(dict[str, Any]).dump_python(values)`: models dumped to dicts by their own
/// serializer, other values inferred.
///
/// # Errors
///
/// `PydanticSerializationError` of a value the serializer does not know.
pub fn dump_any_dict(values: &Dict) -> Result<Dict, Error> {
    match serialize::model_dump(&Value::Dict(values.clone()), &DumpOptions::default())? {
        Value::Dict(dict) => Ok(dict),
        _ => Ok(Dict::new()),
    }
}

/// `InitSettingsSource`: the values given to the class, each under the preferred alias of
/// its field.
#[derive(Debug, Clone)]
pub struct InitSettingsSource {
    /// `self.init_kwargs`.
    pub init_kwargs: Dict,
    /// `self.nested_model_default_partial_update`.
    pub nested_model_default_partial_update: bool,
}

impl InitSettingsSource {
    /// `InitSettingsSource(settings_cls, init_kwargs, nested_model_default_partial_update)`.
    ///
    /// # Errors
    ///
    /// `AttributeError` for a key that is not a `str` unless the class is case-sensitive.
    pub fn new(
        class: &Arc<ModelClass>,
        case_sensitive: bool,
        init_kwargs: &Dict,
        nested_model_default_partial_update: bool,
    ) -> Result<Self, Error> {
        let include_name = validate_by_name_enabled(&class.config);
        let normalize = |key: &Value| -> Result<Value, Error> {
            if case_sensitive {
                Ok(key.clone())
            } else {
                Ok(Value::Str(lower_key(key)?))
            }
        };
        let mut remaining: Vec<Value> = Vec::new();
        for (key, _) in init_kwargs.iter() {
            remaining.push(key.clone());
        }
        // normalized name -> the given keys that share it
        let mut normalized: Vec<(Value, Vec<Value>)> = Vec::new();
        for (key, _) in init_kwargs.iter() {
            let name = normalize(key)?;
            match normalized.iter_mut().find(|(n, _)| py_eq(n, &name)) {
                Some(entry) => entry.1.push(key.clone()),
                None => normalized.push((name, vec![key.clone()])),
            }
        }
        let mut kwargs = Dict::new();
        for model_field in &class.fields {
            let info = FieldInfo::of(model_field);
            let canonical = get_alias_names(&model_field.name, &info, true, false, true);
            let mut matchable =
                get_alias_names(&model_field.name, &info, case_sensitive, false, true);
            if include_name {
                let name = if case_sensitive {
                    model_field.name.clone()
                } else {
                    eos_time::pystr::lower(&model_field.name)
                };
                if !matchable.contains(&name) {
                    matchable.push(name);
                }
            }
            let mut matched: Vec<Value> = Vec::new();
            for name in &matchable {
                let name = Value::Str(name.clone());
                if let Some((_, originals)) = normalized.iter().find(|(n, _)| py_eq(n, &name)) {
                    for original in originals {
                        if remaining.iter().any(|r| py_eq(r, original)) {
                            matched.push(original.clone());
                        }
                    }
                }
            }
            if let Some(first) = matched.first() {
                let preferred = canonical
                    .first()
                    .cloned()
                    .unwrap_or_else(|| model_field.name.clone());
                remaining.retain(|r| !matched.iter().any(|m| py_eq(m, r)));
                if let Some(value) = init_kwargs.get(first) {
                    kwargs.insert(Value::Str(preferred), value.clone());
                }
            }
        }
        for (key, value) in init_kwargs.iter() {
            if remaining.iter().any(|r| py_eq(r, key)) {
                kwargs.insert(key.clone(), value.clone());
            }
        }
        Ok(Self {
            init_kwargs: kwargs,
            nested_model_default_partial_update,
        })
    }

    /// `source()`.
    ///
    /// # Errors
    ///
    /// `PydanticSerializationError` of the dump with `nested_model_default_partial_update`.
    pub fn call(&self) -> Result<Dict, Error> {
        if self.nested_model_default_partial_update {
            dump_any_dict(&self.init_kwargs)
        } else {
            Ok(self.init_kwargs.clone())
        }
    }
}

/// The discriminators of a field: the keys that hold each one's value and the default's
/// value.
pub type DiscriminatorTags = Vec<(Vec<String>, Value)>;

/// `DefaultSettingsSource`: with `nested_model_default_partial_update`, the dumps of the
/// fields whose default is a model instance, so that other sources update them in part.
#[derive(Debug, Clone)]
pub struct DefaultSettingsSource {
    /// `self.defaults`.
    pub defaults: Dict,
    /// Per discriminated field: the keys that hold each discriminator's value and the
    /// default's value (`self._discriminator_tags`).
    pub discriminator_tags: Vec<(String, DiscriminatorTags)>,
    /// `self.nested_model_default_partial_update`.
    pub nested_model_default_partial_update: bool,
}

impl DefaultSettingsSource {
    /// `DefaultSettingsSource(settings_cls, nested_model_default_partial_update)`.
    ///
    /// # Errors
    ///
    /// `PydanticSerializationError` of a default's dump.
    pub fn new(
        class: &Arc<ModelClass>,
        nested_model_default_partial_update: bool,
    ) -> Result<Self, Error> {
        let mut defaults = Dict::new();
        let mut discriminator_tags = Vec::new();
        if nested_model_default_partial_update {
            for model_field in &class.fields {
                let info = FieldInfo::of(model_field);
                let discriminator = info.field.discriminator.clone();
                let aliases = get_alias_names(&model_field.name, &info, true, false, true);
                let preferred = aliases[0].clone();
                if let FieldDefault::Value(default @ Value::Model(_)) = &info.field.default {
                    defaults.insert(
                        Value::Str(preferred.clone()),
                        serialize::model_dump(default, &DumpOptions::default())?,
                    );
                    if let (Some(name), Value::Model(instance)) = (discriminator, default) {
                        let mut keys = vec![name.clone()];
                        if let Some(member) = instance.class.field(&name) {
                            let alias = FieldInfo::of(member).validation_alias();
                            if alias.len() == 1 {
                                keys.push(alias[0].clone());
                            }
                        }
                        let tag = instance.get(&name).cloned().unwrap_or(Value::None);
                        discriminator_tags.push((preferred, vec![(keys, tag)]));
                    }
                }
            }
        }
        Ok(Self {
            defaults,
            discriminator_tags,
            nested_model_default_partial_update,
        })
    }

    /// `source()` with `current_state`, the merged values of the sources before it.
    #[must_use]
    pub fn call(&self, current_state: &Dict) -> Dict {
        let mut defaults = self.defaults.clone();
        for (alias, discriminators) in &self.discriminator_tags {
            let Some(Value::Dict(value)) = current_state.get_str(alias) else {
                continue;
            };
            let other = discriminators.iter().any(|(keys, default_tag)| {
                keys.iter().any(|key| {
                    value
                        .get_str(key)
                        .is_some_and(|tag| !py_eq(tag, default_tag))
                })
            });
            if other {
                defaults.remove(&Value::Str(alias.clone()));
            }
        }
        defaults
    }
}
