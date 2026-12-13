//! `pydantic_settings/main.py:BaseSettings`: building the sources of a settings class
//! (`_settings_init_sources`), merging their values in priority order
//! (`_settings_build_values`, `_settings_restore_init_kwarg_names`) and validating the
//! result (`BaseModel.__init__(**values)`).

use std::path::Path;
use std::sync::Arc;

use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Dict, Value, py_eq};

use crate::base::{DefaultSettingsSource, InitSettingsSource, deep_update_owned};
use crate::config::{PrefixTarget, SettingsConfig};
use crate::deep::{self, Deep};
use crate::env::{EnvOptions, EnvSettingsSource};
use crate::exceptions::{Error, PyError};
use crate::json::JsonConfigSettingsSource;
use crate::pyset::StrSet;
use crate::utils::{
    FieldInfo, get_alias_names, validate_by_alias_enabled, validate_by_name_enabled,
};

/// A settings source.
#[derive(Clone)]
pub enum Source {
    /// `InitSettingsSource`.
    Init(InitSettingsSource),
    /// `EnvSettingsSource`.
    Env(EnvSettingsSource),
    /// `DotEnvSettingsSource` without a file (`env_file=None`): it returns `{}`.
    DotEnv,
    /// `SecretsSettingsSource` without a directory (`secrets_dir=None`): it returns `{}`.
    Secrets,
    /// `JsonConfigSettingsSource`.
    Json(JsonConfigSettingsSource),
    /// `DefaultSettingsSource`.
    Default(DefaultSettingsSource),
    /// A callable source (a function, as `ConfigEOS` gives them) with its `__name__` and
    /// what it returns.
    Function {
        /// `source.__name__`.
        name: String,
        /// `source()`.
        values: Deep<Dict>,
    },
}

impl Source {
    /// The name `_settings_build_values` files the values under: `__name__` of a callable,
    /// the class name of a source object.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Init(_) => "InitSettingsSource".into(),
            Self::Env(source) => source.source_name.into(),
            Self::DotEnv => "DotEnvSettingsSource".into(),
            Self::Secrets => "SecretsSettingsSource".into(),
            Self::Json(_) => "JsonConfigSettingsSource".into(),
            Self::Default(_) => "DefaultSettingsSource".into(),
            Self::Function { name, .. } => name.clone(),
        }
    }

    /// `source()`, after `_set_current_state(current_state)`.
    ///
    /// # Errors
    ///
    /// What the source raises.
    pub fn call(&self, current_state: &Dict) -> Result<Deep<Dict>, Error> {
        match self {
            Self::Init(source) => source.call(),
            Self::Env(source) => source.call(),
            Self::DotEnv | Self::Secrets => Ok(Deep::default()),
            Self::Json(source) => source.call(),
            Self::Default(source) => Ok(Deep::new(source.call(current_state))),
            Self::Function { values, .. } => Ok(values.clone()),
        }
    }
}

/// The four sources `settings_customise_sources` receives.
#[derive(Clone)]
pub struct BuiltinSources {
    /// `init_settings`.
    pub init: Source,
    /// `env_settings`.
    pub env: Source,
    /// `dotenv_settings`.
    pub dotenv: Source,
    /// `file_secret_settings`.
    pub secrets: Source,
}

/// What a settings class reads besides its init values: the environment (`os.environ` in
/// its order) and the working directory that relative paths count from.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// `os.environ`.
    pub environ: &'a [(String, String)],
    /// `Path.cwd()`.
    pub cwd: &'a Path,
}

/// `settings_customise_sources(settings_cls, init, env, dotenv, secrets)`.
pub type CustomiseFn = Arc<
    dyn Fn(&SettingsClass, BuiltinSources, Inputs<'_>) -> Result<Vec<Source>, Error> + Send + Sync,
>;

/// A subclass of `BaseSettings`: its model (declared with
/// [`crate::config::base_settings_model_config`] and its own pydantic keys), its settings
/// config and its `settings_customise_sources`, `None` for the default order (init, env,
/// dotenv, secrets).
#[derive(Clone)]
pub struct SettingsClass {
    /// The model.
    pub model: Arc<ModelClass>,
    /// The settings keys of `model_config`.
    pub config: SettingsConfig,
    /// `settings_customise_sources`.
    pub customise: Option<CustomiseFn>,
}

/// The keyword arguments of `BaseSettings.__init__` that the port has: the overrides of
/// the config (`_case_sensitive=` and so on) and the values.
#[derive(Debug, Clone, Default)]
pub struct InitArgs {
    /// `_case_sensitive`.
    pub case_sensitive: Option<bool>,
    /// `_nested_model_default_partial_update`.
    pub nested_model_default_partial_update: Option<bool>,
    /// `_env_prefix`.
    pub env_prefix: Option<String>,
    /// `_env_prefix_target`.
    pub env_prefix_target: Option<PrefixTarget>,
    /// `_env_ignore_empty`.
    pub env_ignore_empty: Option<bool>,
    /// `_env_nested_delimiter`.
    pub env_nested_delimiter: Option<String>,
    /// `_env_nested_max_split`.
    pub env_nested_max_split: Option<i64>,
    /// `_env_parse_none_str`.
    pub env_parse_none_str: Option<String>,
    /// `_env_parse_enums`.
    pub env_parse_enums: Option<bool>,
    /// `**values`.
    pub values: Dict,
}

/// `cls._settings_init_sources(...)`: the sources in priority order (the default source
/// last) and the init values, a copy of `args.values`.
///
/// # Errors
///
/// What building a source raises (a JSON file the class reads, a key that is no `str`),
/// and `NotPorted` for a dotenv file or a secrets directory.
pub fn settings_init_sources(
    class: &SettingsClass,
    args: &InitArgs,
    inputs: Inputs<'_>,
) -> Result<(Vec<Source>, Deep<Dict>), Error> {
    let config = &class.config;
    let nested = args
        .nested_model_default_partial_update
        .unwrap_or(config.nested_model_default_partial_update);
    let default = DefaultSettingsSource::new(&class.model, nested)?;
    let init = InitSettingsSource::new(&class.model, config.case_sensitive, &args.values, nested)?;
    let options = EnvOptions {
        case_sensitive: args.case_sensitive,
        env_prefix: args.env_prefix.clone(),
        env_prefix_target: args.env_prefix_target,
        env_nested_delimiter: args.env_nested_delimiter.clone(),
        env_nested_max_split: args.env_nested_max_split,
        env_ignore_empty: args.env_ignore_empty,
        env_parse_none_str: args.env_parse_none_str.clone(),
        env_parse_enums: args.env_parse_enums,
    };
    let env = EnvSettingsSource::new(&class.model, config, &options, inputs.environ);
    if config.env_file.is_some() {
        return Err(Error::NotPorted("DotEnvSettingsSource with an env_file"));
    }
    if config.secrets_dir.is_some() {
        return Err(Error::NotPorted("SecretsSettingsSource with a secrets_dir"));
    }
    let builtin = BuiltinSources {
        init: Source::Init(init),
        env: Source::Env(env),
        dotenv: Source::DotEnv,
        secrets: Source::Secrets,
    };
    let mut sources = match &class.customise {
        Some(customise) => customise(class, builtin, inputs)?,
        None => vec![builtin.init, builtin.env, builtin.dotenv, builtin.secrets],
    };
    sources.push(Source::Default(default));
    Ok((sources, Deep::new(args.values.clone())))
}

/// What `_settings_build_values` computes: the values to validate and, as the debug log
/// shows them, the values of each source by name in priority order.
#[derive(Debug, Clone)]
pub struct Built {
    /// The values passed to the model.
    pub values: Deep<Dict>,
    /// `states`: source name to its values.
    pub states: Vec<(String, Deep<Dict>)>,
}

/// `cls._settings_build_values(sources, init_kwargs)`.
///
/// # Errors
///
/// What a source raises when it is called.
pub fn settings_build_values(
    class: &SettingsClass,
    sources: &[Source],
    init_kwargs: &Dict,
) -> Result<Built, Error> {
    if sources.is_empty() {
        return Ok(Built {
            values: Deep::default(),
            states: Vec::new(),
        });
    }
    // Held in `Deep` so that an error of a source drops them level by level too.
    let mut state: Deep<Dict> = Deep::default();
    let mut defaults: Deep<Dict> = Deep::default();
    let mut states: Vec<(String, Deep<Dict>)> = Vec::new();
    for source in sources {
        let name = source.name();
        let source_state = source.call(&state)?;
        if let Source::Default(_) = source {
            defaults = source_state.clone();
        }
        let copy = source_state.clone();
        match states.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 = copy,
            None => states.push((name, copy)),
        }
        state = deep_update_owned(source_state.into_inner(), state.into_inner());
    }
    let mut stripped: Deep<Dict> = Deep::default();
    for (key, value) in state.into_inner().into_pairs() {
        let keep = defaults
            .get(&key)
            .is_none_or(|default| !py_eq(default, &value));
        if keep {
            deep::insert(&mut stripped, key, value);
        } else {
            deep::drop_value(value);
            deep::drop_value(key);
        }
    }
    restore_init_kwarg_names(&class.model, init_kwargs, &mut stripped)?;
    Ok(Built {
        values: stripped,
        states,
    })
}

/// `_settings_restore_init_kwarg_names(settings_cls, init_kwargs, state, init_state)`: a
/// value given under a name of a field that the sources passed under its preferred alias
/// goes back under the given name (at the end of the dict).
fn restore_init_kwarg_names(
    class: &Arc<ModelClass>,
    init_kwargs: &Dict,
    state: &mut Dict,
) -> Result<(), Error> {
    if init_kwargs.is_empty() || state.is_empty() {
        return Ok(());
    }
    let str_keys = |dict: &Dict| -> Vec<String> {
        dict.iter()
            .filter_map(|(k, _)| match k {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    };
    let state_names = StrSet::from_items(str_keys(state).iter().map(String::as_str));
    let init_names = StrSet::from_items(str_keys(init_kwargs).iter().map(String::as_str));
    let by_alias = validate_by_alias_enabled(&class.config);
    let by_name = validate_by_name_enabled(&class.config);
    for model_field in &class.fields {
        let info = FieldInfo::of(model_field);
        let (aliases, _) = get_alias_names(&model_field.name, &info, true, false, by_alias);
        let mut matchable = StrSet::from_items(aliases.iter().map(String::as_str));
        if by_name {
            matchable.add(&model_field.name);
        }
        let init_name = init_names.intersection(&matchable);
        let state_name = state_names.intersection(&matchable);
        let Some(target) = init_name.iter().next() else {
            continue;
        };
        if state_name.is_empty() {
            continue;
        }
        let source_key = aliases
            .iter()
            .find(|a| state_name.contains(a))
            .cloned()
            .unwrap_or_else(|| {
                if state_name.contains(&model_field.name) {
                    model_field.name.clone()
                } else {
                    state_name.iter().next().unwrap_or_default().to_owned()
                }
            });
        let Some(value) = state.remove(&Value::Str(source_key.clone())) else {
            return Err(PyError::new("KeyError", eos_pvlib::pystr::repr(&source_key)).into());
        };
        for key in state_name.iter() {
            if key != source_key
                && let Some(other) = state.remove(&Value::Str(key.to_owned()))
            {
                deep::drop_value(other);
            }
        }
        deep::insert(state, Value::Str(target.to_owned()), value);
    }
    Ok(())
}

/// `BaseModel.__init__(**values)` of the settings model.
///
/// # Errors
///
/// `TypeError: keywords must be strings` for a key that is no `str`, the
/// `ValidationError`, or an exception of a validator function.
pub fn validate(class: &SettingsClass, values: &Dict) -> Result<Deep<Value>, Error> {
    if values.iter().any(|(k, _)| !matches!(k, Value::Str(_))) {
        return Err(PyError::new("TypeError", "keywords must be strings").into());
    }
    let values = Deep::new(Value::Dict(values.clone()));
    // Stopgap, kept: validation drops copies of the validated fields recursively.
    let validated = deep::on_stack_for(deep::depth(&values), || {
        model::model_validate(&class.model, &values, None)
    })?;
    Ok(Deep::new(validated?))
}

/// `cls(**args)`: the settings instance. The sources and the values merged for it are
/// dropped level by level.
///
/// # Errors
///
/// What building or calling a source raises, and what validation raises.
pub fn construct(
    class: &SettingsClass,
    args: &InitArgs,
    inputs: Inputs<'_>,
) -> Result<Deep<Value>, Error> {
    let (sources, init_kwargs) = settings_init_sources(class, args, inputs)?;
    let built = settings_build_values(class, &sources, &init_kwargs)?;
    validate(class, &built.values)
}
