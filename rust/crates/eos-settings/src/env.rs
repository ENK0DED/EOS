//! `pydantic_settings/sources/providers/env.py:EnvSettingsSource` and the parts of
//! `sources/base.py:PydanticBaseEnvSettingsSource` it inherits: the environment variables
//! of each field, the JSON decoding of complex fields, the nested variables with
//! `env_nested_delimiter`, and the case-insensitive names of nested fields.
//!
//! The environment is an input (`os.environ` in its order), never read from the process.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::model::{self, ValidateOptions};
use eos_pydantic::schema::{AliasChoice, Config, ModelClass, Type, ValidationAlias};
use eos_pydantic::value::{Dict, ExtObject, ExtValue, Value};

use crate::base::deep_update_owned;
use crate::config::{PrefixTarget, SettingsConfig};
use crate::deep::{self, Deep};
use crate::exceptions::{Error, PyError};
use crate::pyjson;
use crate::utils::{
    EnvValue, FieldInfo, annotation_enum_name_to_val, annotation_is_complex, get_alias_names,
    is_union, literal_has_numeric_enum, parse_env_vars, strip_annotated, type_args, union_args,
    union_has_strict_types, union_is_complex, validate_by_alias_enabled, validate_by_name_enabled,
};

/// An `EnvNoneType`: the value `env_parse_none_str`, a `str` that the source turns into
/// `None` before it returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvNone(pub String);

impl ExtObject for EnvNone {
    fn type_name(&self) -> &str {
        "EnvNoneType"
    }

    fn repr(&self) -> String {
        eos_pvlib::pystr::repr(&self.0)
    }

    fn str(&self) -> String {
        self.0.clone()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| other.0 == self.0)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        matches!(class, "EnvNoneType" | "str")
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn env_value(value: &EnvValue) -> Value {
    if value.none {
        Value::Ext(ExtValue(Arc::new(EnvNone(value.text.clone()))))
    } else {
        Value::Str(value.text.clone())
    }
}

fn as_env_none(value: &Value) -> Option<&str> {
    match value {
        Value::Ext(ext) => ext
            .0
            .as_any()
            .downcast_ref::<EnvNone>()
            .map(|n| n.0.as_str()),
        _ => None,
    }
}

/// `isinstance(value, str)`: the text of a `str`, an `EnvNoneType` or a member of a str enum.
fn str_text(value: &Value) -> Option<&str> {
    value.as_str_like().or_else(|| as_env_none(value))
}

/// Python's truth value of the few kinds of value an environment variable becomes.
fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Str(s) => !s.is_empty(),
        Value::Dict(d) => !d.is_empty(),
        Value::List(l) | Value::Tuple(l) => !l.is_empty(),
        Value::Ext(_) => as_env_none(value).is_none_or(|t| !t.is_empty()),
        _ => true,
    }
}

/// What `next_field` finds: a field of a model, or a raw type (the value type of a dict).
#[derive(Clone)]
pub enum Target {
    /// A `FieldInfo` and the config of the model that owns it.
    Field(Box<FieldInfo>, Config),
    /// A type that is not a field.
    Raw(Type),
}

/// `EnvSettingsSource`.
#[derive(Clone)]
pub struct EnvSettingsSource {
    /// The settings model.
    pub class: Arc<ModelClass>,
    /// `self.case_sensitive`.
    pub case_sensitive: bool,
    /// `self.env_prefix`.
    pub env_prefix: String,
    /// `self.env_prefix_target`.
    pub env_prefix_target: PrefixTarget,
    /// `self.env_ignore_empty`.
    pub env_ignore_empty: bool,
    /// `self.env_parse_none_str`.
    pub env_parse_none_str: Option<String>,
    /// `self.env_parse_enums`.
    pub env_parse_enums: Option<bool>,
    /// `self.env_nested_delimiter`.
    pub env_nested_delimiter: Option<String>,
    /// `self.maxsplit`: `(env_nested_max_split or 0) - 1`, `None` where that is below
    /// `i64::MIN` (`env_nested_max_split=-2**63`): Python holds the int, and `str.split`
    /// raises `OverflowError` for it.
    pub maxsplit: Option<i64>,
    /// `self.config.get('enable_decoding')`.
    pub enable_decoding: bool,
    /// `self.env_vars`.
    pub env_vars: Vec<(String, EnvValue)>,
    /// The class name the errors give (`EnvSettingsSource`, `DotEnvSettingsSource`).
    pub source_name: &'static str,
}

/// The arguments of `EnvSettingsSource(...)` that override the settings config.
#[derive(Debug, Clone, Default)]
pub struct EnvOptions {
    /// `case_sensitive=`.
    pub case_sensitive: Option<bool>,
    /// `env_prefix=`.
    pub env_prefix: Option<String>,
    /// `env_prefix_target=`.
    pub env_prefix_target: Option<PrefixTarget>,
    /// `env_nested_delimiter=`.
    pub env_nested_delimiter: Option<String>,
    /// `env_nested_max_split=`.
    pub env_nested_max_split: Option<i64>,
    /// `env_ignore_empty=`.
    pub env_ignore_empty: Option<bool>,
    /// `env_parse_none_str=`.
    pub env_parse_none_str: Option<String>,
    /// `env_parse_enums=`.
    pub env_parse_enums: Option<bool>,
}

impl EnvSettingsSource {
    /// `EnvSettingsSource(settings_cls, ...)` over the environment `environ`.
    #[must_use]
    pub fn new(
        class: &Arc<ModelClass>,
        config: &SettingsConfig,
        options: &EnvOptions,
        environ: &[(String, String)],
    ) -> Self {
        let mut source = Self::without_vars(class, config, options);
        source.env_vars = parse_env_vars(
            environ,
            source.case_sensitive,
            source.env_ignore_empty,
            source.env_parse_none_str.as_deref(),
        );
        source
    }

    /// The source with its settings and no variables.
    #[must_use]
    pub fn without_vars(
        class: &Arc<ModelClass>,
        config: &SettingsConfig,
        options: &EnvOptions,
    ) -> Self {
        let max_split = options.env_nested_max_split.or(config.env_nested_max_split);
        Self {
            class: Arc::clone(class),
            case_sensitive: options.case_sensitive.unwrap_or(config.case_sensitive),
            env_prefix: options
                .env_prefix
                .clone()
                .unwrap_or_else(|| config.env_prefix.clone()),
            env_prefix_target: options
                .env_prefix_target
                .unwrap_or(config.env_prefix_target),
            env_ignore_empty: options.env_ignore_empty.unwrap_or(config.env_ignore_empty),
            env_parse_none_str: options
                .env_parse_none_str
                .clone()
                .or_else(|| config.env_parse_none_str.clone()),
            env_parse_enums: options.env_parse_enums.or(config.env_parse_enums),
            env_nested_delimiter: options
                .env_nested_delimiter
                .clone()
                .or_else(|| config.env_nested_delimiter.clone()),
            maxsplit: max_split.unwrap_or(0).checked_sub(1),
            enable_decoding: config.enable_decoding,
            env_vars: Vec::new(),
            source_name: "EnvSettingsSource",
        }
    }

    fn apply_case(&self, value: &str) -> String {
        if self.case_sensitive {
            value.to_owned()
        } else {
            eos_time::pystr::lower(value)
        }
    }

    fn get_env(&self, name: &str) -> Option<&EnvValue> {
        self.env_vars
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    /// `_extract_field_info(field, field_name, model_config)`: `(field_key, env_name,
    /// value_is_complex)` per name of the field.
    #[must_use]
    pub fn extract_field_info(
        &self,
        field: &FieldInfo,
        field_name: &str,
        model_config: &Config,
    ) -> Vec<(String, String, bool)> {
        let mut infos = Vec::new();
        // `v_alias`: `None` where aliases do not validate, else `convert_to_aliases()` of an
        // `AliasChoices` (one list per choice) or an `AliasPath` (one flat list), or the `str`.
        let alias = if validate_by_alias_enabled(model_config) {
            field.validation_alias()
        } else {
            None
        };
        let aliased = match &alias {
            None => false,
            Some(ValidationAlias::Name(name)) => !name.is_empty(),
            Some(ValidationAlias::Choices(choices)) => !choices.is_empty(),
            Some(ValidationAlias::Path(_)) => true,
        };
        if aliased {
            let prefix = if matches!(
                self.env_prefix_target,
                PrefixTarget::Alias | PrefixTarget::All
            ) {
                self.env_prefix.as_str()
            } else {
                ""
            };
            let mut push = |key: &str, complex: bool| {
                infos.push((
                    key.to_owned(),
                    self.apply_case(&format!("{prefix}{key}")),
                    complex,
                ));
            };
            match &alias {
                Some(ValidationAlias::Choices(choices)) => {
                    for choice in choices {
                        match choice {
                            AliasChoice::Name(name) => push(name, false),
                            AliasChoice::Path(path) => push(&path.first, !path.rest.is_empty()),
                        }
                    }
                }
                Some(ValidationAlias::Path(path)) => push(&path.first, !path.rest.is_empty()),
                Some(ValidationAlias::Name(name)) => push(name, false),
                None => {}
            }
        }
        if !aliased || validate_by_name_enabled(model_config) {
            let prefix = if matches!(
                self.env_prefix_target,
                PrefixTarget::Variable | PrefixTarget::All
            ) {
                self.env_prefix.as_str()
            } else {
                ""
            };
            let complex =
                is_union(&field.annotation) && union_is_complex(&field.annotation, &field.metadata);
            infos.push((
                field_name.to_owned(),
                self.apply_case(&format!("{prefix}{field_name}")),
                complex,
            ));
        }
        infos
    }

    /// `_matches_alias_path_head(field, key)`: whether `key` is the first key of a path of
    /// more than one item in the validation alias of the field.
    fn matches_alias_path_head(&self, field: &FieldInfo, key: &str) -> bool {
        field
            .alias_path_heads()
            .iter()
            .any(|head| self.apply_case(head) == key)
    }

    /// `get_field_value(field, field_name)`.
    fn get_field_value(
        &self,
        field: &FieldInfo,
        field_name: &str,
    ) -> (Option<Value>, String, bool) {
        let mut found = None;
        let mut key = String::new();
        let mut complex = false;
        for (field_key, env_name, value_is_complex) in
            self.extract_field_info(field, field_name, &self.class.config)
        {
            key = field_key;
            complex = value_is_complex;
            if let Some(value) = self.get_env(&env_name) {
                found = Some(env_value(value));
                break;
            }
        }
        (found, key, complex)
    }

    /// `_get_resolved_field_value(field, field_name)`.
    fn get_resolved_field_value(
        &self,
        field: &FieldInfo,
        field_name: &str,
    ) -> (Option<Value>, String, bool) {
        let (value, key, complex) = self.get_field_value(field, field_name);
        if !(complex || (validate_by_name_enabled(&self.class.config) && key == field_name)) {
            // `extract_field_info` gives at least the field name.
            let infos = self.extract_field_info(field, field_name, &self.class.config);
            if let Some((preferred, _, false)) = infos.first() {
                return (value, preferred.clone(), complex);
            }
        }
        (value, key, complex)
    }

    /// `_field_is_complex(field)`: whether the field is complex, and whether a value that is
    /// no JSON may stay a string.
    fn field_is_complex(field: &FieldInfo) -> (bool, bool) {
        if annotation_is_complex(&field.annotation, &field.metadata) {
            (true, false)
        } else if is_union(&field.annotation)
            && union_is_complex(&field.annotation, &field.metadata)
        {
            (true, true)
        } else {
            (false, false)
        }
    }

    /// `decode_complex_value(field_name, field, value)`: `json.loads(value)`, or the value
    /// itself with `enable_decoding=False`.
    fn decode_complex_value(&self, with_field: bool, value: &Value) -> Result<Value, Error> {
        if with_field && !self.enable_decoding {
            return Ok(value.clone());
        }
        match str_text(value) {
            Some(text) => Ok(pyjson::loads(text)?),
            None => Err(PyError::new(
                "TypeError",
                format!(
                    "the JSON object must be str, bytes or bytearray, not {}",
                    value.type_name()
                ),
            )
            .into()),
        }
    }

    fn parse_enums(&self, annotation: &Type, value: Value) -> Value {
        if self.env_parse_enums != Some(true) {
            return value;
        }
        let name = match &value {
            Value::Ext(_) => as_env_none(&value).map(|t| Value::Str(t.to_owned())),
            other => Some(other.clone()),
        };
        name.and_then(|name| annotation_enum_name_to_val(annotation, &name))
            .unwrap_or(value)
    }

    /// `prepare_field_value(field_name, field, value, value_is_complex)`.
    ///
    /// # Errors
    ///
    /// What decoding raises: `JSONDecodeError` of a complex field that must be JSON,
    /// `ValueError`, `RecursionError`, `TypeError`.
    pub fn prepare_field_value(
        &self,
        field_name: &str,
        field: &FieldInfo,
        value: Option<Value>,
        value_is_complex: bool,
    ) -> Result<Option<Deep<Value>>, Error> {
        let (is_complex, allow_parse_failure) = Self::field_is_complex(field);
        let value = value.map(|v| self.parse_enums(&field.annotation, v));
        if is_complex || value_is_complex {
            match value {
                Some(value) if as_env_none(&value).is_some() => return Ok(Some(Deep::new(value))),
                None => {
                    let built = self.explode_env_vars(field_name, field)?;
                    if !built.is_empty() {
                        return Ok(Some(Deep::new(Value::Dict(built.into_inner()))));
                    }
                }
                Some(value) => {
                    let decoded = match self.decode_complex_value(true, &value) {
                        Ok(decoded) => decoded,
                        Err(error) if error.is_value_error() && allow_parse_failure => value,
                        Err(error) => return Err(error),
                    };
                    if let Value::Dict(dict) = decoded {
                        let exploded = self.explode_env_vars(field_name, field)?;
                        let merged = deep_update_owned(dict, exploded.into_inner());
                        return Ok(Some(Deep::new(Value::Dict(merged.into_inner()))));
                    }
                    return Ok(Some(Deep::new(decoded)));
                }
            }
        } else if let Some(value) = value {
            return Ok(Some(Deep::new(self.coerce_env_val_strict(
                Some(&Target::Field(
                    Box::new(field.clone()),
                    self.class.config.clone(),
                )),
                value,
            )?)));
        }
        Ok(None)
    }

    /// `next_field(field, key, case_sensitive)`: the field of a nested model, or the value
    /// type of a dict, that the part `key` of a variable name leads to.
    #[must_use]
    pub fn next_field(&self, field: Option<&Target>, key: &str) -> Option<Target> {
        let annotation = match field? {
            Target::Field(info, _) => info.annotation.clone(),
            Target::Raw(raw) => raw.clone(),
        };
        if let Type::Dict(_, value) = &annotation {
            return Some(Target::Raw((**value).clone()));
        }
        for arg in type_args(&annotation) {
            if let Some(found) = self.next_field(Some(&Target::Raw(arg)), key) {
                return Some(found);
            }
        }
        if let Type::Model(class) = &annotation {
            for model_field in &class.fields {
                let info = FieldInfo::of(model_field);
                for (_, env_name, _) in
                    self.extract_field_info(&info, &model_field.name, &class.config)
                {
                    let matched = if self.case_sensitive {
                        model_field.name == key || env_name == key
                    } else {
                        eos_time::pystr::lower(&model_field.name) == eos_time::pystr::lower(key)
                            || eos_time::pystr::lower(&env_name) == eos_time::pystr::lower(key)
                    };
                    if matched {
                        return Some(Target::Field(Box::new(info), class.config.clone()));
                    }
                }
            }
        }
        None
    }

    /// `_raw_union_is_complex(annotation)`.
    fn raw_union_is_complex(annotation: &Type) -> bool {
        let mut union = annotation;
        while let Type::Annotated(inner, _) = union {
            union = inner;
        }
        is_union(union) && union_is_complex(union, &[])
    }

    /// `explode_env_vars(field_name, field, env_vars)`: the variables below the field,
    /// split at the nested delimiter into nested dicts.
    ///
    /// # Errors
    ///
    /// What decoding a complex nested field raises.
    pub fn explode_env_vars(
        &self,
        field_name: &str,
        field: &FieldInfo,
    ) -> Result<Deep<Dict>, Error> {
        let Some(delimiter) = self
            .env_nested_delimiter
            .as_deref()
            .filter(|d| !d.is_empty())
        else {
            return Ok(Deep::default());
        };
        // `ann is dict or _lenient_issubclass(get_origin(ann), dict)`.
        let is_dict = match &field.annotation {
            Type::Dict(_, _) => true,
            Type::Bare(form) => matches!(**form, Type::Dict(_, _)),
            _ => false,
        };
        let prefixes: Vec<String> = self
            .extract_field_info(field, field_name, &self.class.config)
            .into_iter()
            .map(|(_, env_name, _)| format!("{env_name}{delimiter}"))
            .collect();
        let top = Target::Field(Box::new(field.clone()), self.class.config.clone());
        // In `Deep`, so that an error drops it level by level.
        let mut result: Deep<Dict> = Deep::default();
        for (env_name, raw) in &self.env_vars {
            let Some(prefix) = prefixes.iter().find(|p| env_name.starts_with(p.as_str())) else {
                continue;
            };
            let rest = &env_name[prefix.len()..];
            let Some(maxsplit) = self.maxsplit else {
                return Err(PyError::new(
                    "OverflowError",
                    "Python int too large to convert to C ssize_t",
                )
                .into());
            };
            let mut parts = py_split(rest, delimiter, usize::try_from(maxsplit).ok());
            let last_key = parts.pop().unwrap_or_default();
            let mut target: Option<Target> = Some(top.clone());
            for key in &parts {
                target = self.next_field(target.as_ref(), key);
            }
            target = self.next_field(target.as_ref(), &last_key);
            let mut env_val = env_value(raw);
            if (target.is_some() || is_dict) && truthy(&env_val) {
                let (is_complex, allow_json_failure) = match &target {
                    Some(Target::Field(info, _)) => {
                        let mut found = Self::field_is_complex(info);
                        if !found.0 && self.matches_alias_path_head(info, &last_key) {
                            // The value sits under the first key of an `AliasPath`: decoded so
                            // that pydantic can follow the path into it.
                            found = (true, true);
                        }
                        env_val = self.parse_enums(&info.annotation, env_val);
                        found
                    }
                    Some(Target::Raw(raw_type)) => {
                        let complex = annotation_is_complex(raw_type, &[]);
                        if !complex && Self::raw_union_is_complex(raw_type) {
                            env_val = self.decode_union_value(&env_val)?;
                        }
                        (complex, true)
                    }
                    None => (true, true),
                };
                if is_complex {
                    let with_field = matches!(target, Some(Target::Field(..)));
                    match self.decode_complex_value(with_field, &env_val) {
                        Ok(decoded) => env_val = decoded,
                        Err(error) if error.is_value_error() && allow_json_failure => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            // `env_var = env_var.setdefault(key, {})` for each key while `env_var` is a dict,
            // then `env_var[last_key] = ...` if it still is one. Python walks the keys before
            // it decodes; a failure discards `result` either way.
            deep::at_path(&mut result, &parts, |node| -> Result<(), Error> {
                let Some(node) = node else {
                    deep::drop_value(env_val);
                    return Ok(());
                };
                let assign = match node.get_str(&last_key) {
                    None => true,
                    Some(existing) => {
                        as_env_none(&env_val).is_none()
                            || matches!(existing, Value::Dict(d) if d.is_empty())
                    }
                };
                if assign {
                    let coerced = self.coerce_env_val_strict(target.as_ref(), env_val)?;
                    // The value it replaces may be as deep as a name has delimiters.
                    deep::insert(node, Value::Str(last_key.clone()), coerced);
                } else {
                    deep::drop_value(env_val);
                }
                Ok(())
            })?;
        }
        Ok(result)
    }

    /// `_decode_union_value(field_name, field, value)`: a JSON array or object, else the
    /// string as it is. The decoding settings of the field around it are not ported apart
    /// from `enable_decoding`.
    ///
    /// # Errors
    ///
    /// What decoding raises other than a `ValueError` (`RecursionError`), and
    /// [`pyjson::JsonError::LoneSurrogate`] for a list or dict that holds one. A scalar that
    /// holds a lone surrogate is given up like any other scalar.
    fn decode_union_value(&self, value: &Value) -> Result<Value, Error> {
        if !self.enable_decoding {
            return Ok(value.clone());
        }
        let decoded = match str_text(value) {
            Some(text) => pyjson::loads_container(text).map_err(Error::from),
            // The `TypeError` of `json.loads`.
            None => self.decode_complex_value(false, value).map(|other| {
                deep::drop_value(other);
                None
            }),
        };
        match decoded {
            Ok(Some(container)) => Ok(container),
            Ok(None) => Ok(value.clone()),
            Err(error) if error.is_value_error() => Ok(value.clone()),
            Err(error) => Err(error),
        }
    }

    /// `_coerce_env_val_strict(field, value)`: with `strict=True` in the config, a union of
    /// a strict type or a literal of int enum members, the string validated by
    /// `TypeAdapter(field.annotation)` (with the default config), or the JSON it holds.
    ///
    /// # Errors
    ///
    /// What `json.loads` raises apart from `JSONDecodeError`, and an exception of a
    /// validator function.
    pub fn coerce_env_val_strict(
        &self,
        field: Option<&Target>,
        value: Value,
    ) -> Result<Value, Error> {
        let mut should_coerce = self.class.config.strict;
        let info = match field {
            Some(Target::Field(info, _)) => Some(info),
            _ => None,
        };
        if let Some(info) = info
            && !should_coerce
        {
            should_coerce = (is_union(&info.annotation)
                && union_has_strict_types(&info.annotation))
                || literal_has_numeric_enum(&info.annotation);
        }
        let (Some(info), true) = (info, should_coerce) else {
            return Ok(value);
        };
        let Some(text) = str_text(&value).map(str::to_owned) else {
            return Ok(value);
        };
        if self.env_parse_none_str.as_deref() == Some(text.as_str()) {
            return Ok(value);
        }
        match type_adapter_validate(&info.annotation, &value)? {
            Some(validated) => Ok(validated),
            None => match pyjson::loads(&text) {
                Ok(decoded) if !matches!(decoded, Value::Str(_)) => {
                    Ok(type_adapter_validate(&info.annotation, &decoded)?.unwrap_or(value))
                }
                Ok(_) => Ok(value),
                Err(error @ pyjson::JsonError::Decode { .. }) => {
                    let _ = error;
                    Ok(value)
                }
                Err(error) => Err(error.into()),
            },
        }
    }

    /// `source()`: the value of each field, under its preferred key.
    ///
    /// # Errors
    ///
    /// `SettingsError` "error parsing value for field ..." from a `ValueError` of decoding;
    /// a `RecursionError` or `TypeError` of decoding as it is.
    pub fn call(&self) -> Result<Deep<Dict>, Error> {
        let mut data: Deep<Dict> = Deep::default();
        for model_field in &self.class.fields {
            let info = FieldInfo::of(model_field);
            let (value, key, complex) = self.get_resolved_field_value(&info, &model_field.name);
            let value = match self.prepare_field_value(&model_field.name, &info, value, complex) {
                Ok(value) => value,
                Err(error) if error.is_value_error() => {
                    return Err(Error::Settings {
                        message: format!(
                            "error parsing value for field \"{}\" from source \"{}\"",
                            model_field.name, self.source_name
                        ),
                        cause: Some(Box::new(error)),
                    });
                }
                Err(error) => return Err(error),
            };
            // `if field_value is not None`: also a decoded JSON `null`.
            let Some(value) = value.filter(|v| !matches!(**v, Value::None)) else {
                continue;
            };
            let mut value = value.into_inner();
            if self.env_parse_none_str.is_some() {
                value = match value {
                    Value::Dict(dict) => {
                        let replaced = replace_env_none_type_values(&dict);
                        deep::drop_dict(dict);
                        Value::Dict(replaced)
                    }
                    other if as_env_none(&other).is_some() => Value::None,
                    other => other,
                };
            }
            match value {
                Value::Dict(dict) if !self.case_sensitive => {
                    let replaced = replace_field_names_case_insensitively(&info, dict);
                    deep::insert(
                        &mut data,
                        Value::Str(key),
                        Value::Dict(replaced.into_inner()),
                    );
                }
                value => deep::insert(&mut data, Value::Str(key), value),
            }
        }
        Ok(data)
    }
}

/// `TypeAdapter(annotation).validate_python(value)`, `None` for a `ValidationError`.
fn type_adapter_validate(annotation: &Type, value: &Value) -> Result<Option<Value>, Error> {
    // Stopgap, kept: the `ValidationError` holds copies of the input, dropped recursively.
    deep::on_stack_for(deep::depth(value), || {
        match TypeAdapter::new(annotation).validate_python(value, ValidateOptions::default()) {
            Ok(validated) => Ok(Some(validated)),
            Err(model::Error::Validation(_)) => Ok(None),
            Err(model::Error::Raised(raised)) => Err(Error::Raised(raised)),
        }
    })?
}

/// `_replace_env_none_type_values(field_value)`: `None` for each `EnvNoneType` in the dict
/// and the dicts in it.
fn replace_env_none_type_values(values: &Dict) -> Dict {
    let replaced = deep::rebuild_dict(
        values,
        |value, _| matches!(value, Value::Dict(_)),
        |value, _| {
            Ok::<_, std::convert::Infallible>(if as_env_none(value).is_some() {
                Value::None
            } else {
                value.clone()
            })
        },
    );
    match replaced {
        Ok(dict) => dict,
        Err(never) => match never {},
    }
}

/// `_unwrap_optional_annotation(annotation)`.
fn unwrap_optional(annotation: &Type) -> Type {
    if is_union(annotation) {
        let args = union_args(annotation);
        if args.len() == 2
            && args.iter().any(|a| matches!(a, Type::None))
            && let Some(arg) = args.into_iter().find(|a| !matches!(a, Type::None))
        {
            return arg;
        }
    }
    annotation.clone()
}

fn model_of(annotation: &Type) -> Option<Arc<ModelClass>> {
    match strip_annotated(&unwrap_optional(annotation)) {
        Type::Model(class) => Some(Arc::clone(class)),
        _ => None,
    }
}

/// `_replace_field_names_case_insensitively(field, field_values)`: the keys of a nested
/// model's dict replaced by the names of its fields, found without regard to case.
///
/// It recurses only into the dicts of nested models, as deep as the models nest.
#[must_use]
pub fn replace_field_names_case_insensitively(field: &FieldInfo, values: Dict) -> Deep<Dict> {
    let mut out: Deep<Dict> = Deep::default();
    for (name, value) in values.into_pairs() {
        let Some(class) = model_of(&field.annotation) else {
            deep::insert(&mut out, name, value);
            continue;
        };
        let wanted = name.as_str_like().map(eos_time::pystr::lower);
        let mut found: Option<(String, FieldInfo)> = None;
        for model_field in &class.fields {
            let info = FieldInfo::of(model_field);
            let (aliases, _) = get_alias_names(
                &model_field.name,
                &info,
                true,
                false,
                validate_by_alias_enabled(&class.config),
            );
            if let Some(alias) = aliases
                .into_iter()
                .find(|a| Some(eos_time::pystr::lower(a)) == wanted)
            {
                found = Some((alias, info));
                break;
            }
        }
        let Some((key, info)) = found else {
            deep::insert(&mut out, name, value);
            continue;
        };
        match value {
            Value::Dict(dict) if model_of(&info.annotation).is_some() => {
                let replaced = replace_field_names_case_insensitively(&info, dict);
                deep::insert(
                    &mut out,
                    Value::Str(key),
                    Value::Dict(replaced.into_inner()),
                );
            }
            value => deep::insert(&mut out, Value::Str(key), value),
        }
    }
    out
}

/// `text.split(sep, maxsplit)` of Python for the nested delimiter, which
/// `explode_env_vars` only splits at when it is not empty; `maxsplit` `None` for no limit
/// (a negative `maxsplit`).
fn py_split(text: &str, sep: &str, maxsplit: Option<usize>) -> Vec<String> {
    if sep.is_empty() {
        // Not reached: Python raises `ValueError: empty separator`.
        return vec![text.to_owned()];
    }
    let mut parts = Vec::new();
    let mut rest = text;
    while maxsplit.is_none_or(|limit| parts.len() < limit) {
        let Some((part, after)) = rest.split_once(sep) else {
            break;
        };
        parts.push(part.to_owned());
        rest = after;
    }
    parts.push(rest.to_owned());
    parts
}
