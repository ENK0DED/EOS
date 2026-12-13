//! `pydantic_settings/sources/base.py`: the sources of init values and of defaults, and the
//! deep update of pydantic (`pydantic/_internal/_utils.py:deep_update`) that merges them.

use std::sync::Arc;

use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::schema::{Default as FieldDefault, ModelClass, SerMode, Type, ValidationAlias};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::value::{Dict, Value, py_eq};

use crate::deep::{self, Deep};
use crate::exceptions::Error;
use crate::utils::{
    FieldInfo, get_alias_names, lower_key, validate_by_alias_enabled, validate_by_name_enabled,
};

/// `deep_update(mapping, updating_mapping)`: a copy of `mapping` with the entries of the
/// update, dicts under the same key merged the same way, at any depth (see [`deep`]).
#[must_use]
pub fn deep_update(mapping: &Dict, update: &Dict) -> Deep<Dict> {
    deep_update_owned(mapping.clone(), update.clone())
}

/// [`deep_update`] of dicts the caller gives up.
#[must_use]
pub fn deep_update_owned(mapping: Dict, update: Dict) -> Deep<Dict> {
    // Only the mode of `_merge_settings` stops at a model.
    Deep::new(deep::update(mapping, update, deep::Update::Deep).unwrap_or_default())
}

/// `TypeAdapter(dict[str, Any]).dump_python(values)`: models dumped to dicts by their own
/// serializer, other values inferred, up to pydantic-core's recursion guard.
///
/// # Errors
///
/// `PydanticSerializationError` of a value the serializer does not know.
pub fn dump_any_dict(values: &Dict) -> Result<Deep<Dict>, Error> {
    let adapter = TypeAdapter::new(&Type::dict(Type::Str, Type::Any));
    let values = Deep::new(Value::Dict(values.clone()));
    // Stopgap, kept: the serializer recurses once per level.
    let dumped = deep::on_stack_for(deep::depth(&values), || {
        adapter.dump_python(&values, SerMode::Python)
    })?;
    match dumped? {
        Value::Dict(dumped) => Ok(Deep::new(dumped)),
        other => {
            deep::drop_value(other);
            Ok(Deep::new(Dict::new()))
        }
    }
}

/// `InitSettingsSource`: the values given to the class, each under the preferred alias of
/// its field.
#[derive(Debug, Clone)]
pub struct InitSettingsSource {
    /// `self.init_kwargs`.
    pub init_kwargs: Deep<Dict>,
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
        let by_alias = validate_by_alias_enabled(&class.config);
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
        let mut kwargs = Deep::new(Dict::new());
        for model_field in &class.fields {
            let info = FieldInfo::of(model_field);
            let (canonical, _) = get_alias_names(&model_field.name, &info, true, false, by_alias);
            let (mut matchable, _) =
                get_alias_names(&model_field.name, &info, case_sensitive, false, by_alias);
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
                    deep::insert(&mut kwargs, Value::Str(preferred), value.clone());
                }
            }
        }
        for (key, value) in init_kwargs.iter() {
            if remaining.iter().any(|r| py_eq(r, key)) {
                deep::insert(&mut kwargs, key.clone(), value.clone());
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
    pub fn call(&self) -> Result<Deep<Dict>, Error> {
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
            let by_alias = validate_by_alias_enabled(&class.config);
            for model_field in &class.fields {
                let info = FieldInfo::of(model_field);
                let discriminator = info.field.discriminator.clone();
                // `get_alias_names` gives at least one name: the field name or an alias.
                let (aliases, _) = get_alias_names(&model_field.name, &info, true, false, by_alias);
                let Some(preferred) = aliases.first().cloned() else {
                    continue;
                };
                if let FieldDefault::Value(default @ Value::Model(_)) = &info.field.default {
                    defaults.insert(
                        Value::Str(preferred.clone()),
                        serialize::model_dump(default, &DumpOptions::default())?,
                    );
                    if let (Some(name), Value::Model(instance)) = (discriminator, default) {
                        let mut keys = vec![name.clone()];
                        // `_get_discriminator_keys`: the name, and the validation alias
                        // where it is a `str`.
                        if let Some(member) = instance.class.field(&name)
                            && let Some(ValidationAlias::Name(alias)) =
                                FieldInfo::of(member).validation_alias()
                        {
                            keys.push(alias);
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
