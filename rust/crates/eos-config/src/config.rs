//! `config/config.py:ConfigEOS`: the configuration of EOS, built from its sources in
//! priority order (command line, runtime settings, environment, dotenv, configuration file,
//! init values, data folder, secrets, defaults), with the nested access, the merging,
//! resetting and reverting of the runtime settings and the saving to the configuration file.
//!
//! Python's `ConfigEOS` is a singleton whose state lives in class variables; here it is an
//! ordinary value ([`ConfigEos`]) that owns that state. The server holds one value behind a
//! lock and passes it to the handlers; every change goes through `&mut self`.
//!
//! What Python reads from the process is an argument: the environment, the working folder,
//! the platform folders and the command line ([`Inputs`]), the clock and the temporary
//! folder ([`Host`]), the services of the models ([`Runtime`]). The model operations run
//! with that runtime installed (`eos_commonsettings::runtime::scoped`), its `config` being
//! this configuration's `general` section.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use eos_commonsettings::runtime::Runtime;
use eos_coremodel::pydantic::{DumpArgs, PrivateStore};
use eos_devsettings::formersettings::{
    CurrentDevices, FORMER_IMPORT_LIMIT, convert_client_devices, convert_client_value,
    is_former_version, uses_direct_marketing,
};
use eos_pydantic::ext::PathObject;
use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::DumpOptions;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value, py_eq, try_py_eq};
use eos_settings::eosconfig;
use eos_settings::settings::{self as settings_mod, InitArgs};

use crate::base::computed;
use crate::classes::{Classes, Sections, classes};
use crate::configmigrate::{
    Environment, Files, MIGRATION_ERROR, migrate_config_data, migrate_config_file,
    migrate_file_data, remove_empty, settings_file, settings_file_data, truthy,
};
use crate::error::{
    Error, class_of, from_core, from_former, from_settings, is_value_error, os_error, raised,
    validation_text, value_error,
};
use crate::general::{Context, GeneralOf, Reference};
use crate::groups::{
    Groups, add_named_values, file_planning, former_import_limit, has_import_limit, import_limit,
    inverters, replaced_groups, without_groups, without_overridden,
};
pub use crate::live::SystemHost;

/// What the configuration reads from the process.
#[derive(Debug, Clone)]
pub struct Inputs {
    /// `os.environ`, in its order.
    pub environ: Vec<(String, String)>,
    /// `Path.cwd()`.
    pub cwd: std::path::PathBuf,
    /// `platformdirs.user_data_dir(APP_NAME, APP_AUTHOR)`.
    pub user_data_dir: String,
    /// `platformdirs.user_config_dir(APP_NAME, APP_AUTHOR)`.
    pub user_config_dir: String,
    /// `__version__`.
    pub version: String,
    /// `ConfigEOS.package_root_path`: the folder of the package `akkudoktoreos`.
    pub package_root: String,
    /// `lazy_config_cli_settings()`: the settings of the command line, as the parser of the
    /// command line (not part of this package) gives them, e.g.
    /// `{"server": {"host": "0.0.0.0"}}`.
    pub cli: Dict,
}

/// The clock and the temporary folders.
pub trait Host: Send + Sync {
    /// `to_datetime(as_string="YYYYMMDDHHmmss")`: now, e.g. `20260916082030`.
    fn timestamp(&self) -> String;

    /// `to_datetime(st_mtime, as_string=True)` of the modification time of a backup.
    fn storage_time(&self, mtime: f64) -> String;

    /// `tempfile.mkdtemp()`: a new folder, as last resort for the configuration file.
    ///
    /// # Errors
    ///
    /// The `OSError` of creating it.
    fn mkdtemp(&self) -> Result<String, Error>;
}

/// `_unsaved_sources`: the sources whose values are not saved to the configuration file.
pub const UNSAVED_SOURCES: [&str; 4] = ["cli", "env", "dotenv", "secrets"];

/// `ConfigEOS`: the configuration and the state Python keeps in its class variables.
pub struct ConfigEos {
    classes: Classes,
    sections: Sections,
    inputs: Inputs,
    host: Arc<dyn Host>,
    runtime: Runtime,
    files: Files,
    /// The `ConfigEOS` instance.
    instance: Value,
    store: PrivateStore,
    /// `_runtime_settings`.
    runtime_settings: Value,
    /// `_runtime_groups`: the paths of the groups that were replaced at runtime. The runtime
    /// settings hold them as a whole, the sources below must not add members to them. Also
    /// the path of the import limit, if it replaces the former one of the inverters.
    runtime_groups: Groups,
    /// `_source_settings`, by source name.
    source_settings: Vec<(String, Dict)>,
    /// `_built_settings_data`.
    built_settings_data: Value,
    /// `_config_file_load_error`.
    load_error: Option<String>,
    /// `_planning_block`.
    planning_block: Option<String>,
    /// `_config_file_in_use`: the settings of the configuration file are in use, from a load
    /// that succeeded. If the file then becomes unreadable, that is an error instead of a
    /// fall back to the defaults.
    file_in_use: bool,
    /// `_config_file_content`: the file as EOS last read or saved it, `None` if its settings
    /// are not in use. The automatic save does not replace a file with another content.
    file_content: Option<Vec<u8>>,
    /// `_config_autosave`.
    autosave: String,
    /// The settings a load of the configuration file gives, see [`ConfigEos::stored`].
    stored: Option<Arc<str>>,
    /// The content [`ConfigEos::load_of`] last tried, and its answer.
    tried: Option<(Vec<u8>, Option<Arc<str>>)>,
    /// `_config_not_saved`: the configuration the automatic save last left out, and the
    /// edited file it kept instead.
    not_saved: Option<(String, Vec<u8>)>,
    /// `_initialized`: a setup succeeded.
    initialized: bool,
    /// `_settings_generation`.
    generation: u64,
}

/// The current device settings, `self.devices`.
struct Devices<'a>(&'a Value);

impl CurrentDevices for Devices<'_> {
    fn device(&self, group: &str, key: &str) -> Option<&ModelInstance> {
        match crate::base::attr(self.0, group) {
            Some(Value::Dict(items)) => match items.get_str(key) {
                Some(Value::Model(device)) => Some(device),
                _ => None,
            },
            _ => None,
        }
    }

    fn grid_connection(&self) -> &Value {
        crate::base::attr(self.0, "grid_connection").unwrap_or(&Value::None)
    }
}

/// Settings classes either declare the config class variable, inherit
/// SettingsBaseModel, or expose the base private UUID (cache and database).
fn is_settings_model(class: &ModelClass) -> bool {
    if matches!(
        class.name.as_str(),
        "SettingsEOS" | "SettingsEOSDefaults" | "ConfigEOS"
    ) {
        return false;
    }
    if class.is_class_var("config") || eos_coremodel::pydantic::is_base_model(class) {
        return true;
    }
    let mut stack: Vec<&ModelClass> = vec![class];
    while let Some(class) = stack.pop() {
        if class.name == "SettingsBaseModel" {
            return true;
        }
        stack.extend(class.bases.iter().map(AsRef::as_ref));
    }
    false
}

pub(crate) fn settings_model_of(value: &Value) -> Option<&ModelInstance> {
    match value {
        Value::Model(instance) if is_settings_model(&instance.class) => Some(instance),
        _ => None,
    }
}

/// `settings.model_dump(exclude_none=True, exclude_unset=True, exclude_computed_fields=True)`
/// of a `SettingsBaseModel`.
fn dump_set_fields(settings: &Value) -> Result<Value, Error> {
    let args = DumpArgs {
        options: DumpOptions {
            exclude_none: true,
            exclude_unset: true,
            ..DumpOptions::default()
        },
        exclude_computed_fields: Some(true),
        ..DumpArgs::default()
    };
    eos_coremodel::pydantic::model_dump(settings, &args).map_err(|e| from_core(&e))
}

/// `path.with_suffix(suffix)` of pathlib 3.13 on the name of a path.
///
/// # Errors
///
/// `ValueError` of an empty name, an invalid suffix or name.
pub fn with_suffix(path: &str, suffix: &str) -> Result<String, Error> {
    let (folder, name) = match path.rfind('/') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => ("", path),
    };
    let stem = stem_of(name);
    if stem.is_empty() {
        return Err(value_error(format!(
            "PosixPath({}) has an empty name",
            eos_time::pystr::repr(path)
        )));
    }
    if !suffix.is_empty() && !(suffix.starts_with('.') && suffix.chars().count() > 1) {
        return Err(value_error(format!(
            "Invalid suffix {}",
            eos_time::pystr::repr(suffix)
        )));
    }
    let new_name = format!("{stem}{suffix}");
    if new_name.contains('/') || new_name == "." {
        return Err(value_error(format!(
            "Invalid name {}",
            eos_time::pystr::repr(&new_name)
        )));
    }
    Ok(format!("{folder}{new_name}"))
}

/// `PurePath.stem` of a name.
fn stem_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if at > 0 && at < name.len() - 1 => &name[..at],
        _ => name,
    }
}

/// `PurePath.suffix` of a name.
fn suffix_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if at > 0 && at < name.len() - 1 => &name[at..],
        _ => "",
    }
}

/// `_merge_settings(settings, update)`: an update merged into the runtime settings like
/// `deep_merge`, also into models (a member of a group that was set as a whole), which
/// stay models. Walked with a stack of its own.
///
/// # Errors
///
/// The `ValidationError` of an update of a model.
pub fn merge_runtime_settings(settings: &Value, update: &Value) -> Result<Value, Error> {
    struct Level {
        merged: Dict,
        update: Vec<(Value, Value)>,
        at: usize,
        key: Option<Value>,
    }
    fn merge_into_model(settings: &Value, update: &Value) -> Result<Value, Error> {
        let Value::Model(instance) = settings else {
            return Ok(update.clone());
        };
        let args = DumpArgs {
            options: DumpOptions {
                exclude_defaults: true,
                ..DumpOptions::default()
            },
            exclude_computed_fields: Some(true),
            ..DumpArgs::default()
        };
        let changed =
            eos_coremodel::pydantic::model_dump(settings, &args).map_err(|e| from_core(&e))?;
        let merged =
            eos_coremodel::pydantic::merge_models(settings, update).map_err(|e| from_core(&e))?;
        let merged =
            eos_coremodel::pydantic::deep_merge(&changed, &merged).map_err(|e| from_core(&e))?;
        model::model_validate(&instance.class, &merged, None)
    }
    let start = |settings: &Value, update: &Value| -> Result<Result<Level, Value>, Error> {
        match (settings, update) {
            (Value::Dict(settings), Value::Dict(update)) => Ok(Ok(Level {
                merged: settings.clone(),
                update: update.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                at: 0,
                key: None,
            })),
            (_, Value::Dict(_)) if settings_model_of(settings).is_some() => {
                Ok(Err(merge_into_model(settings, update)?))
            }
            _ => Ok(Err(update.clone())),
        }
    };
    let mut stack = match start(settings, update)? {
        Ok(level) => vec![level],
        Err(value) => return Ok(value),
    };
    loop {
        let Some(level) = stack.last_mut() else {
            return Ok(Value::None);
        };
        let Some((k, v)) = level.update.get(level.at).cloned() else {
            let Some(done) = stack.pop() else {
                return Ok(Value::None);
            };
            let value = Value::Dict(done.merged);
            match (stack.last_mut(), done.key) {
                (Some(parent), Some(k)) => parent.merged.insert(k, value),
                _ => return Ok(value),
            }
            continue;
        };
        level.at += 1;
        let Some(current) = level.merged.get(&k).cloned() else {
            level.merged.insert(k, v);
            continue;
        };
        match start(&current, &v)? {
            Ok(mut inner) => {
                inner.key = Some(k);
                stack.push(inner);
            }
            Err(value) => level.merged.insert(k, value),
        }
    }
}

impl ConfigEos {
    /// `ConfigEOS(**init)`: the configuration of the classes over `sections`, set up from
    /// its sources.
    ///
    /// # Errors
    ///
    /// What the setup raises ([`ConfigEos::update`]): the `ValidationError` of the
    /// settings, the error of a source (e.g. a `SettingsError` of an environment value
    /// that is no JSON), the `RuntimeError` of a configuration file below the package.
    /// A configuration file that can not be read or that holds an invalid value is no
    /// error: the configuration falls back to the defaults (see [`ConfigEos::load_error`]).
    pub fn new(
        inputs: Inputs,
        sections: Sections,
        host: Arc<dyn Host>,
        runtime: Runtime,
        init: &Dict,
    ) -> Result<Self, Error> {
        let context = Arc::new(Context::new(
            inputs.environ.clone(),
            inputs.cwd.clone(),
            inputs.user_data_dir.clone(),
        ));
        let classes = classes(&context, &sections);
        let files = Files {
            cwd: inputs.cwd.clone(),
        };
        let mut config = Self {
            classes,
            sections,
            inputs,
            host,
            runtime,
            files,
            instance: Value::None,
            store: PrivateStore::new(),
            runtime_settings: Value::Dict(Dict::new()),
            runtime_groups: Groups::new(),
            source_settings: Vec::new(),
            built_settings_data: Value::None,
            load_error: None,
            planning_block: None,
            file_in_use: false,
            file_content: None,
            autosave: String::new(),
            stored: None,
            tried: None,
            not_saved: None,
            initialized: false,
            generation: 0,
        };
        config.setup(init, false)?;
        Ok(config)
    }

    /// The section classes and services supplied to this configuration.
    /// Use scoped when resolving device profiles from the live data folder.
    #[must_use]
    pub fn sections(&self) -> &Sections {
        &self.sections
    }

    /// The classes of this configuration.
    #[must_use]
    pub fn classes(&self) -> &Classes {
        &self.classes
    }

    /// The `ConfigEOS` instance.
    #[must_use]
    pub fn instance(&self) -> &Value {
        &self.instance
    }

    /// A section of the instance, e.g. `config.general`.
    #[must_use]
    pub fn section(&self, name: &str) -> Option<&Value> {
        crate::base::attr(&self.instance, name)
    }

    /// `config_eos.<section>.<field> = value`: an assignment to a field of a section,
    /// validated by the section (`validate_assignment`), that is no setting of any source.
    /// The next setup (a merge, a reset, an update) builds the section again without it.
    /// The server's logging setup (`core/logging.py`) sets `logging.console_level` so.
    ///
    /// # Errors
    ///
    /// `AttributeError` of a section that does not exist, the `ValidationError` of the value.
    pub fn assign(&mut self, section: &str, field: &str, value: Value) -> Result<(), Error> {
        let runtime = self.scoped_runtime();
        let Value::Model(instance) = &mut self.instance else {
            return Err(raised("AttributeError", "the configuration is no model"));
        };
        let Some((_, section_value)) = instance.dict.iter_mut().find(|(name, _)| name == section)
        else {
            return Err(raised(
                "AttributeError",
                format!("'ConfigEOS' object has no attribute '{section}'"),
            ));
        };
        eos_commonsettings::runtime::scoped(runtime, || {
            eos_pydantic::model::setattr(section_value, field, value)
        })
    }

    /// The runtime the models read while this configuration works.
    fn scoped_runtime(&self) -> Runtime {
        let mut runtime = self.runtime.clone();
        let general = self.section("general").cloned().unwrap_or(Value::None);
        runtime.config = match general {
            Value::None => None,
            general => Some(Arc::new(GeneralOf(general))),
        };
        runtime
    }

    /// Runs `f` with the runtime of this configuration installed.
    pub fn scoped<T>(&self, f: impl FnOnce() -> T) -> T {
        eos_commonsettings::runtime::scoped(self.scoped_runtime(), f)
    }

    /// `settings_generation()`: a number that changes whenever the settings may have
    /// changed (every setup and every `set_nested_value`).
    #[must_use]
    pub fn settings_generation(&self) -> u64 {
        self.generation
    }

    /// `planning_block()`: why EOS must not plan, `None` if it may.
    #[must_use]
    pub fn planning_block(&self) -> Option<&str> {
        self.planning_block.as_deref()
    }

    /// `_config_file_load_error`: why the configuration file could not be loaded, `None` if
    /// it was.
    #[must_use]
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// `_runtime_settings`.
    #[must_use]
    pub fn runtime_settings(&self) -> &Value {
        &self.runtime_settings
    }

    /// `_runtime_groups`: the paths of the groups that were replaced at runtime.
    #[must_use]
    pub fn runtime_groups(&self) -> &Groups {
        &self.runtime_groups
    }

    /// `_config_file_in_use`: whether the settings of the configuration file are in use.
    #[must_use]
    pub fn file_in_use(&self) -> bool {
        self.file_in_use
    }

    /// `_source_settings`: the settings of each source by name, of the last setup.
    #[must_use]
    pub fn source_settings(&self) -> &[(String, Dict)] {
        &self.source_settings
    }

    /// `general.config_file_path`.
    #[must_use]
    pub fn config_file_path(&self) -> Option<PathObject> {
        self.classes.context.config_file_path()
    }

    fn remember(&mut self, name: &str, settings: Dict) {
        match self.source_settings.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = settings,
            None => self.source_settings.push((name.to_owned(), settings)),
        }
    }

    fn source(&self, name: &str) -> Option<&Dict> {
        self.source_settings
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, settings)| settings)
    }

    /// `_setup(**init)`: the settings built again from all sources. If that fails, the
    /// previous settings stay in use, and so does what saving them depends on.
    fn setup(&mut self, init: &Dict, require_valid_file: bool) -> Result<(), Error> {
        self.generation += 1;
        let (built, state) = self.scoped(|| self.build(init, require_valid_file));
        let (instance, remembered) = match built {
            Ok(built) => built,
            Err(error) => {
                if self.load_error.as_deref().is_none_or(str::is_empty) {
                    self.load_error = state.load_error;
                }
                return Err(error);
            }
        };
        self.load_error = state.load_error;
        self.planning_block = state.planning_block;
        self.file_in_use = state.settings_loaded;
        for (name, settings) in remembered {
            self.remember(&name, settings);
        }
        self.instance = instance;
        self.store = PrivateStore::new();
        self.not_saved = None;
        self.built_settings_data = self.settings_data()?;
        let is_edited = self.file_content != state.content;
        if is_edited {
            // The file does not hold the last save any more.
            self.autosave.clear();
            self.file_content.clone_from(&state.content);
        }
        let is_unchanged = self.runtime_groups.is_empty()
            && matches!(&self.runtime_settings, Value::Dict(changes) if changes.is_empty());
        if !self.file_in_use {
            self.stored = None;
        } else if is_unchanged {
            self.stored = self.in_effect();
        } else if is_edited {
            self.stored = state.content.and_then(|content| self.load_of(&content));
        }
        self.initialized = true;
        Ok(())
    }

    /// `_build_settings(**init)`: the settings of all sources, and what the setup knows of
    /// the configuration file. At the start, a file with an invalid value is treated like a
    /// file that can not be read: EOS runs without its settings and does not plan. Once a
    /// file is in use, its settings are better than none, so the error is raised, as it is
    /// with `require_valid_file`.
    fn build(&self, init: &Dict, require_valid_file: bool) -> (Result<Built, Error>, FileState) {
        let fall_back = !require_valid_file
            && (!self.initialized
                || (self.load_error.is_some()
                    && self.source("file").is_none_or(Dict::is_empty)
                    && !self.file_in_use));
        let attempt = Attempt {
            init,
            runtime: &self.runtime_settings,
            groups: &self.runtime_groups,
            require_valid_file,
            rejected: None,
            is_trial: false,
            content: None,
        };
        let mut state = self.file_state();
        let built = self.build_sources(attempt, &mut state);
        let built = match built {
            // Else the settings of the file are not the reason, they are not in use.
            Err(Error::Validation(error)) if fall_back && state.load_error.is_none() => {
                // Without the values: one may be a credential.
                let rejected = validation_text(&error, "; ");
                let attempt = Attempt {
                    rejected: Some(&rejected),
                    ..attempt
                };
                match self.build_sources(attempt, &mut state) {
                    Err(Error::Validation(_)) => Err(Error::Validation(error)),
                    built => built,
                }
            }
            built => built,
        };
        (built, state)
    }

    fn file_state(&self) -> FileState {
        FileState {
            load_error: self.load_error.clone(),
            planning_block: self.planning_block.clone(),
            content: self.file_content.clone(),
            settings_loaded: false,
        }
    }

    /// `lazy_file_settings()`: the settings of the configuration file, migrated first.
    /// `higher` are the settings of the environment (env, dotenv), which may name another
    /// site that the device times in the file refer to.
    fn file_settings(
        &self,
        attempt: Attempt<'_>,
        higher: &[&Dict],
        state: &mut FileState,
    ) -> Result<Dict, Error> {
        state.content = None;
        state.load_error = None;
        state.settings_loaded = false;
        let Some(config_file) = self.classes.context.config_file_path() else {
            return Err(raised("RuntimeError", "Config file path not set."));
        };
        let config_file = config_file.text;
        let mut settings = Dict::new();
        let result = self.load_file(attempt, &config_file, higher, state, &mut settings);
        if let Err(error) = result {
            if attempt.require_valid_file && class_of(&error) == MIGRATION_ERROR {
                return Err(error);
            }
            state.load_error = Some(error.to_string());
        }
        let Some(error) = &state.load_error else {
            return Ok(settings);
        };
        if settings.is_empty()
            && !state.settings_loaded
            && self.file_in_use
            && attempt.rejected.is_none()
        {
            if attempt.is_trial {
                return Ok(self.source("file").cloned().unwrap_or_default());
            }
            // The settings in use came from this file. Falling back to the defaults would
            // silently drop them, so the running configuration is kept.
            return Err(value_error(format!(
                "Configuration file '{config_file}' could not be loaded: {}. The running \
                 configuration is kept. Correct the file and reload it (POST /v1/config/reset \
                 or restart EOS).",
                error.trim_end_matches('.')
            )));
        }
        let fallback = if settings.is_empty() {
            "default config"
        } else {
            "its migrated settings"
        };
        eos_log::error!(
            "config.config",
            "Error reading config file '{config_file}' (falling back to {fallback}): \
                 {error}. The configuration is not saved automatically until the file is \
                 loaded, so the file is kept. Fix the file and reload it (POST \
                 /v1/config/reset or restart EOS), or save the current configuration \
                 explicitly (PUT /v1/config/file), which keeps a copy of the file."
        );
        Ok(settings)
    }

    /// The `try` block of `lazy_file_settings()`: what it reads goes into `settings`.
    fn load_file(
        &self,
        attempt: Attempt<'_>,
        config_file: &str,
        higher: &[&Dict],
        state: &mut FileState,
        settings: &mut Dict,
    ) -> Result<(), Error> {
        if let Some(rejected) = attempt.rejected {
            state.planning_block = Some(
                "The configuration file holds an invalid value, see the log. EOS does not plan \
                 and keeps the file. Correct the file and restart EOS."
                    .into(),
            );
            return Err(value_error(rejected));
        }
        let backup = with_suffix(config_file, &format!(".{}", self.host.timestamp()))?;
        let version = &self.inputs.version;
        if migrate_config_file(
            &self.classes,
            &self.files,
            config_file,
            &backup,
            version,
            higher,
        )? {
            // Read before the settings: an edit in between is then not taken as loaded.
            state.content = Some(self.files.read_bytes(config_file)?);
            // JsonConfigSettingsSource for the single, resolved file. Read it through the
            // same bounded reader as migration and backup restore.
            *settings = self.file_source(self.files.read_json(config_file)?)?;
            state.settings_loaded = true;
            // Not before: the file may be unreadable now.
            state.planning_block = None;
        } else {
            state.load_error = Some("the file could not be read or migrated".into());
            let config_data = self.files.read_json(config_file)?;
            // The file can be read, so the migration failed.
            state.planning_block = Some(
                "The configuration file could not be migrated, see the log. EOS does not plan \
                 and keeps the file. Correct the file and restart EOS."
                    .into(),
            );
            if let Value::Dict(migrated) =
                migrate_file_data(&self.classes, &config_data, version, higher)?
            {
                *settings = migrated;
            }
            state.settings_loaded = true;
            // Only the migrated file could not be written.
            state.planning_block = None;
        }
        Ok(())
    }

    /// The settings of a configuration file of the current version.
    fn file_source(&self, data: Value) -> Result<Dict, Error> {
        let class = &self.classes.config_eos;
        let mut values = Dict::new();
        eos_settings::json::dict_update(&mut values, data).map_err(from_settings)?;
        let source = eos_settings::base::InitSettingsSource::new(
            &class.model,
            class.config.case_sensitive,
            &values,
            class.config.nested_model_default_partial_update,
        )
        .map_err(from_settings)?;
        Ok(source.call().map_err(from_settings)?.into_inner())
    }

    /// `setup_config_file()`: the path of the configuration file, which is created if there is
    /// none.
    fn find_config_file(&self) -> Result<(), Error> {
        let mut mkdtemp = || {
            self.host.mkdtemp().map_err(|e| {
                eos_settings::exceptions::Error::Raised(match e {
                    Error::Raised(error) => error,
                    Error::Validation(error) => PyErrorValue {
                        class: "ValidationError".into(),
                        message: error.to_string(),
                    },
                })
            })
        };
        let config_file = eosconfig::setup_config_file(
            &self.inputs.environ,
            &self.inputs.user_config_dir,
            &self.inputs.cwd,
            &self.inputs.version,
            Some(&self.inputs.package_root),
            &mut mkdtemp,
        )
        .map_err(from_settings)?;
        self.classes.context.set_config_file_path(Some(config_file));
        Ok(())
    }

    /// The settings of the sources and the instance validated from them.
    fn build_sources(&self, attempt: Attempt<'_>, state: &mut FileState) -> Result<Built, Error> {
        let class = &self.classes.config_eos;
        let inputs = settings_mod::Inputs {
            environ: &self.inputs.environ,
            cwd: &self.inputs.cwd,
        };
        let args = InitArgs {
            values: attempt.init.clone(),
            ..InitArgs::default()
        };
        let (builtin, init_kwargs) =
            settings_mod::settings_init_sources(class, &args, inputs).map_err(from_settings)?;
        let call = |position: usize| -> Result<Dict, Error> {
            match builtin.get(position) {
                Some(source) => source
                    .call(&Dict::new())
                    .map(eos_settings::deep::Deep::into_inner)
                    .map_err(from_settings),
                None => Ok(Dict::new()),
            }
        };
        // `loaded_settings()`: each source once, in priority sequence.
        let cli = self.inputs.cli.clone();
        let runtime = match attempt.runtime {
            Value::Dict(settings) => settings.clone(),
            _ => Dict::new(),
        };
        let env = call(1)?;
        let dotenv = Dict::new();
        let file = if let Some(content) = attempt.content {
            let text = eos_settings::json::decode_utf8(content).map_err(from_settings)?;
            self.file_source(settings_file(&text)?)?
        } else {
            self.find_config_file()?;
            self.file_settings(attempt, &[&env, &dotenv], state)?
        };
        let init_values = call(0)?;
        let data_folder = eosconfig::data_folder_path_settings(
            &self.inputs.environ,
            &self.inputs.user_data_dir,
            &self.inputs.cwd,
        )
        .map_err(from_settings)?;
        let secrets = Dict::new();
        let loaded = vec![
            cli,
            runtime,
            env,
            dotenv,
            Dict::new(),
            file,
            init_values,
            data_folder,
            secrets,
        ];
        let section = eosconfig::former_section(&loaded);
        let mut values = Vec::new();
        let mut remembered = Vec::new();
        for (position, (_, name)) in eosconfig::CONFIG_EOS_SOURCES.iter().enumerate() {
            let settings = eosconfig::loaded_source(&loaded[position], section)
                .map_err(from_settings)?
                .into_inner();
            let settings = match name {
                Some(name) => {
                    let (settings, kept) = remembered_source(&settings)?;
                    if *name == "cli" {
                        // The only one above the runtime settings.
                        remembered.push(((*name).to_owned(), kept));
                        settings
                    } else {
                        remembered
                            .push(((*name).to_owned(), without_groups(&kept, attempt.groups)));
                        without_groups(&settings, attempt.groups)
                    }
                }
                None if position == RUNTIME_SOURCE => {
                    with_former_import_limit(settings, &loaded, attempt.groups)?
                }
                None => settings,
            };
            values.push(settings);
        }
        let mut sources = eosconfig::config_eos_sources(values);
        if let Some(default) = builtin.last() {
            sources.push(default.clone());
        }
        let built = settings_mod::settings_build_values(class, &sources, &init_kwargs)
            .map_err(from_settings)?;
        let instance = settings_mod::validate(class, &built.values)
            .map_err(from_settings)?
            .into_inner();
        Ok((instance, remembered))
    }

    /// `_settings_data()`: the settings as JSON data, without computed fields, defaults and
    /// `None`; with an unsaved GENETIC0, also the SoC age.
    fn settings_data(&self) -> Result<Value, Error> {
        let mut data = self.scoped(|| settings_file_data(&self.instance))?;
        if self.unsaved_genetic0_source().is_some()
            && let Value::Dict(root) = &mut data
        {
            let age = self
                .section("optimization")
                .and_then(|o| crate::base::attr(o, "measurement_max_age_seconds"))
                .cloned()
                .unwrap_or(Value::None);
            let key = Value::from("optimization");
            if root.get(&key).is_none() {
                root.insert(key.clone(), Value::Dict(Dict::new()));
            }
            if let Some(Value::Dict(optimization)) = root.get_mut(&key)
                && optimization
                    .get_str("measurement_max_age_seconds")
                    .is_none()
            {
                optimization.insert(Value::from("measurement_max_age_seconds"), age);
            }
        }
        Ok(data)
    }

    /// `_unsaved_genetic0_source()`: the source, e.g. the environment, if only such an
    /// unsaved one selects GENETIC0.
    #[must_use]
    pub fn unsaved_genetic0_source(&self) -> Option<&'static str> {
        let mut algorithms: Vec<(&'static str, Value)> = Vec::new();
        for name in ["cli", "runtime", "env", "dotenv", "file", "init", "secrets"] {
            let settings = if name == "runtime" {
                match &self.runtime_settings {
                    Value::Dict(settings) => Some(settings),
                    _ => None,
                }
            } else {
                self.source(name)
            };
            if let Some(Value::Dict(optimization)) =
                settings.and_then(|s| s.get_str("optimization"))
                && let Some(algorithm) = optimization.get_str("algorithm")
            {
                algorithms.push((name, algorithm.clone()));
            }
        }
        let genetic0 = Value::from("GENETIC0");
        let (selecting, algorithm) = algorithms.first()?;
        let saved_genetic0 = algorithms
            .iter()
            .any(|(name, a)| !UNSAVED_SOURCES.contains(name) && py_eq(a, &genetic0));
        if !UNSAVED_SOURCES.contains(selecting) || saved_genetic0 {
            return None;
        }
        py_eq(algorithm, &genetic0).then_some(*selecting)
    }

    /// `to_config_json()`: the configuration as it is saved: without computed fields,
    /// defaults, `None`, empty values and the values that only unsaved sources give, with
    /// `general.version`, as `json.dumps(indent=4, sort_keys=True, ensure_ascii=False)`.
    ///
    /// # Errors
    ///
    /// The errors of the dump.
    pub fn to_config_json(&self) -> Result<String, Error> {
        let mut root = self.settings_data()?;
        if let Value::Dict(config) = &mut root {
            let mut genetic0 = self.unsaved_genetic0_source();
            let runtime = match &self.runtime_settings {
                Value::Dict(settings) => Some(settings),
                _ => None,
            };
            let saved = [self.source("file"), self.source("init"), runtime];
            if saved.iter().any(|settings| {
                matches!(settings.and_then(|s| s.get_str("optimization")),
                    Some(Value::Dict(o)) if o.get_str("measurement_max_age_seconds").is_some())
            }) {
                genetic0 = None;
            }
            let empty = Dict::new();
            let file = self.source("file").map(|d| Value::Dict(d.clone()));
            let init = self.source("init").map(|d| Value::Dict(d.clone()));
            for name in UNSAVED_SOURCES {
                let mut unsaved = self.source(name).unwrap_or(&empty).clone();
                if Some(name) == genetic0 {
                    let mut optimization = Dict::from_str_pairs(vec![(
                        "measurement_max_age_seconds".into(),
                        Value::from(
                            eos_commonsettings::optimization::GENETIC0_MEASUREMENT_MAX_AGE_SECONDS,
                        ),
                    )]);
                    if let Some(Value::Dict(own)) = unsaved.get_str("optimization") {
                        for (k, v) in own.iter() {
                            optimization.insert(k.clone(), v.clone());
                        }
                    }
                    unsaved.insert(Value::from("optimization"), Value::Dict(optimization));
                }
                eosconfig::keep_out_of_config_file(
                    config,
                    &unsaved,
                    Some(&self.built_settings_data),
                    file.as_ref(),
                    init.as_ref(),
                    Some(&self.runtime_settings),
                );
            }
        }
        let mut cleaned = match remove_empty(root) {
            Value::Dict(cleaned) => cleaned,
            other => {
                return Err(raised(
                    "TypeError",
                    format!(
                        "Configuration serialization error: root element must be a dictionary, \
                         got {}",
                        other.type_name()
                    ),
                ));
            }
        };
        let general = Value::from("general");
        if cleaned.get(&general).is_none() {
            cleaned.insert(general.clone(), Value::Dict(Dict::new()));
        }
        match cleaned.get_mut(&general) {
            Some(Value::Dict(section)) => {
                section.insert(
                    Value::from("version"),
                    Value::from(self.inputs.version.as_str()),
                );
            }
            Some(other) => {
                return Err(raised(
                    "TypeError",
                    format!(
                        "'{}' object does not support item assignment",
                        other.type_name()
                    ),
                ));
            }
            None => {}
        }
        let options = eos_coremodel::pyjson::DumpsOptions {
            indent: Some(eos_coremodel::pyjson::Indent::Width(4)),
            sort_keys: true,
            ensure_ascii: false,
            ..eos_coremodel::pyjson::DumpsOptions::default()
        };
        eos_coremodel::pyjson::dumps(&Value::Dict(cleaned), &options).map_err(|e| from_core(&e))
    }

    /// `to_config_file()`: the configuration saved to the configuration file. A file that
    /// could not be loaded is kept as `<stem>.unreadable.<timestamp>` next to it.
    ///
    /// # Errors
    ///
    /// `ValueError` of a planning block (the file could not be migrated or holds an invalid
    /// value), the `OSError` of the copy or the write.
    pub fn to_config_file(&mut self) -> Result<(), Error> {
        let Some(path) = self.config_file_path() else {
            return Err(value_error("Configuration file path unknown."));
        };
        if let Some(block) = &self.planning_block {
            return Err(value_error(block.clone()));
        }
        let config_json = self.to_config_json()?;
        let path = path.text;
        crate::configmigrate::check_config_size(&path, config_json.len() as u64)?;
        if self.files.exists(&path)?
            && (self.load_error.is_some() || self.has_unloaded_syntax_error(&path))
        {
            // The current configuration does not hold the content of the file: keep it.
            let (folder, name) = match path.rfind('/') {
                Some(at) => (&path[..=at], &path[at + 1..]),
                None => ("", path.as_str()),
            };
            let unreadable = format!(
                "{folder}{}.unreadable.{}",
                stem_of(name),
                self.host.timestamp()
            );
            let unreadable = self.files.back_up(&path, &unreadable)?;
            self.scoped(|| {
                eos_log::warning!(
                    "config.config",
                    "Kept a copy of the configuration file that could not be loaded as \
                         '{unreadable}'."
                );
            });
        }
        self.files.write_config_file(&path, &config_json)?;
        let stored = self.load_of(config_json.as_bytes());
        self.saved(config_json, stored);
        Ok(())
    }

    /// The settings that a load of the configuration file gives, as EOS last loaded or saved
    /// it, in the form of [`ConfigEos::in_effect`]. `None` if that is not known, e.g. for a
    /// file that could not be loaded.
    #[must_use]
    pub fn stored(&self) -> Option<&Arc<str>> {
        self.stored.as_ref()
    }

    /// All settings in effect as text, to compare them. Unlike the text of the file it has the
    /// defaults, null and what other sources give, but neither computed fields nor the version
    /// of the file. It holds secrets.
    #[must_use]
    pub fn in_effect(&self) -> Option<Arc<str>> {
        self.scoped(|| settings_text(&self.instance))
    }

    /// The settings that a load of a configuration file with this content would give without
    /// the changes at runtime. `None` if it would fail. The file itself is not read.
    fn load_of(&mut self, content: &[u8]) -> Option<Arc<str>> {
        if let Some((tried, settings)) = &self.tried
            && tried == content
        {
            return settings.clone();
        }
        let attempt = Attempt {
            init: &Dict::new(),
            runtime: &Value::Dict(Dict::new()),
            groups: &Groups::new(),
            require_valid_file: true,
            rejected: None,
            is_trial: true,
            content: Some(content),
        };
        let mut state = self.file_state();
        // The load itself has logged its warnings.
        let settings = eos_log::with_sink(None, || {
            self.scoped(|| {
                let (instance, _) = self.build_sources(attempt, &mut state).ok()?;
                settings_text(&instance)
            })
        });
        self.tried = Some((content.to_vec(), settings.clone()));
        settings
    }

    /// The file now holds the running configuration, and a load of it gives `stored`.
    fn saved(&mut self, config_json: String, stored: Option<Arc<str>>) {
        self.load_error = None;
        self.file_in_use = true;
        self.file_content = Some(config_json.as_bytes().to_vec());
        self.stored = stored;
        self.autosave = config_json;
        self.not_saved = None;
    }

    /// `_has_unloaded_syntax_error(config_file)`: whether the file was edited since EOS last
    /// read or saved it and is no JSON object now. EOS has not tried to load such a file yet,
    /// so there is no load error.
    fn has_unloaded_syntax_error(&self, path: &str) -> bool {
        // A file that can not be read can not be copied either, and an explicit save may
        // still replace it.
        self.files.read_bytes(path).is_ok_and(|content| {
            self.file_content.as_ref() != Some(&content)
                && !matches!(file_data(&content), Some(Value::Dict(_)))
        })
    }

    /// `autosave()`: the configuration saved if the save mode is `AUTOMATIC` and it changed
    /// since the last save. Never a file that could not be loaded, which the current
    /// configuration would replace by the defaults, nor one that was edited since EOS last
    /// read or saved it: the edit would be lost.
    ///
    /// # Errors
    ///
    /// Those of [`ConfigEos::to_config_file`], the `OSError` of a configuration file that can
    /// not be read, so an edit may be in it.
    pub fn autosave(&mut self) -> Result<(), Error> {
        let Some(pending) = self.pending_autosave()? else {
            return Ok(());
        };
        match pending.due()? {
            Due::Nothing => Ok(()),
            Due::Edited(content) => {
                let not_saved = Some((pending.json, content));
                if self.not_saved != not_saved {
                    // Not at every interval.
                    self.not_saved = not_saved;
                    let path = pending.path;
                    self.scoped(|| {
                        eos_log::warning!(
                            "config.config",
                            "The configuration file '{path}' was changed since EOS last \
                                 read or saved it. The current configuration is not saved \
                                 automatically, so the file is kept. Reload the file (POST \
                                 /v1/config/reset or restart EOS), or replace it by the \
                                 current configuration (PUT /v1/config/file)."
                        );
                    });
                }
                Ok(())
            }
            Due::Save => {
                // An edit that could not be loaded was undone: the file holds the settings in
                // use.
                self.load_error = None;
                self.to_config_file()
            }
        }
    }

    /// The automatic save of the configuration of this moment, also for another thread while
    /// the configuration is in use. `None` if it is not saved automatically. Tell a
    /// successful write with [`ConfigEos::autosaved`].
    ///
    /// # Errors
    ///
    /// A configuration without a file or a text.
    pub fn pending_autosave(&mut self) -> Result<Option<PendingSave>, Error> {
        let automatic = match self
            .section("general")
            .and_then(|g| crate::base::attr(g, "config_save_mode"))
        {
            Some(Value::Enum(member)) => member.name() == "AUTOMATIC",
            Some(Value::Str(text)) => text == "AUTOMATIC",
            _ => false,
        };
        if !automatic || (self.load_error.is_some() && self.file_content.is_none()) {
            return Ok(None); // EOS runs without the file, which was logged
        }
        let json = self.to_config_json()?;
        let Some(path) = self.config_file_path().map(|path| path.text) else {
            return Err(value_error("Configuration file path unknown."));
        };
        Ok(Some(PendingSave {
            files: self.files.clone(),
            path,
            changed: json != self.autosave,
            stored: self.load_of(json.as_bytes()),
            json,
            known: self.file_content.clone(),
            minimum: eosconfig::config_minimum_content(&self.inputs.version).into_bytes(),
            load_failed: self.load_error.is_some(),
            block: self.planning_block.clone(),
        }))
    }

    /// Notes that a pending save was written. Without it the file would count as edited.
    pub fn autosaved(&mut self, save: PendingSave) {
        if self
            .config_file_path()
            .is_some_and(|path| path.text == save.path)
        {
            self.saved(save.json, save.stored);
        }
    }

    /// `update()`: all settings built again from their sources.
    ///
    /// # Errors
    ///
    /// What the setup raises; the previous settings stay in use.
    pub fn update(&mut self) -> Result<(), Error> {
        self.setup(&Dict::new(), false)
    }

    /// `merge_settings(settings)`: the set fields of a `SettingsEOS` merged into the
    /// runtime settings.
    ///
    /// # Errors
    ///
    /// `ValueError` for another value, else as [`ConfigEos::merge_settings_from_dict`].
    pub fn merge_settings(&mut self, settings: &Value) -> Result<(), Error> {
        let is_settings_eos = matches!(settings, Value::Model(instance)
            if { let mut stack = vec![instance.class.as_ref()]; let mut found = false;
                 while let Some(c) = stack.pop() { if c.name == "SettingsEOS" { found = true; break; }
                     stack.extend(c.bases.iter().map(AsRef::as_ref)); } found });
        if !is_settings_eos {
            return Err(value_error(format!(
                "Settings must be an instance of SettingsEOS: '{}'.",
                settings.str()
            )));
        }
        let options = DumpOptions {
            exclude_none: true,
            exclude_unset: true,
            exclude_computed_fields: true,
            ..DumpOptions::default()
        };
        let data = eos_pydantic::serialize::model_dump(settings, &options)
            .map_err(|e| raised(e.class, e.message))?;
        match data {
            Value::Dict(data) => self.merge_settings_from_dict(&data),
            _ => Ok(()),
        }
    }

    /// Convert legacy client devices before the REST model drops unknown fields.
    /// Returns only changed devices so a current partial update keeps its field set.
    ///
    /// # Errors
    ///
    /// Returns the conversion error for incompatible former settings.
    pub fn converted_devices(&self, body: &Value) -> Result<Option<Dict>, Error> {
        let Some(Value::Dict(devices)) = crate::base::attr(body, "devices") else {
            return Ok(None);
        };
        let direct = self
            .section("feedintariff")
            .and_then(|f| crate::base::attr(f, "direct_marketing_enabled"));
        let current = self.section("devices").unwrap_or(&Value::None);
        let converted = convert_client_devices(
            devices,
            &Devices(current),
            false,
            is_former_version(body),
            uses_direct_marketing(body, direct),
        )
        .map_err(from_former)?;
        Ok(converted.changed.then_some(converted.devices))
    }

    /// `merge_settings_from_dict(data)`: the data merged into the runtime settings, which
    /// have priority over the environment and the configuration file; the settings are
    /// built again. The former device fields are converted.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of the settings, the `ValueError` of a former value that can
    /// not be converted; the runtime settings stay as they were.
    pub fn merge_settings_from_dict(&mut self, data: &Dict) -> Result<(), Error> {
        let mut data = Value::Dict(data.clone());
        if let Some(converted) = self.converted_devices(&data)?
            && let Value::Dict(fields) = &mut data
        {
            fields.insert(Value::from("devices"), Value::Dict(converted));
        }
        let settings = self.scoped(|| merge_runtime_settings(&self.runtime_settings, &data))?;
        let mut groups = self.runtime_groups.clone();
        if groups.contains(&inverters()) && has_import_limit(&data) {
            groups.insert(import_limit());
        }
        self.replace_runtime_settings(settings, groups, false)
    }

    /// `reset_settings()`: the runtime settings dropped, the settings built again from the
    /// environment, the configuration file and the defaults.
    ///
    /// # Errors
    ///
    /// What the setup raises, also for an invalid value in the configuration file or a file
    /// that can not be migrated; the settings then stay as they are.
    pub fn reset_settings(&mut self) -> Result<(), Error> {
        self.replace_runtime_settings(Value::Dict(Dict::new()), Groups::new(), true)
    }

    /// `_replace_runtime_settings(settings, groups, require_valid_file)`. If the setup fails,
    /// the settings provided before stay in use.
    fn replace_runtime_settings(
        &mut self,
        settings: Value,
        groups: Groups,
        require_valid_file: bool,
    ) -> Result<(), Error> {
        let previous = std::mem::replace(&mut self.runtime_settings, settings);
        let previous_groups = std::mem::replace(&mut self.runtime_groups, groups);
        let result = self.setup(&Dict::new(), require_valid_file);
        if result.is_err() {
            self.runtime_settings = previous;
            self.runtime_groups = previous_groups;
        }
        result
    }

    /// The settings of the environment that override the configuration file, the highest
    /// priority first.
    fn environment_settings(&self) -> Vec<&Dict> {
        ["env", "dotenv"]
            .into_iter()
            .filter_map(|name| self.source(name))
            .collect()
    }

    /// The settings of a backup. An invalid value is an error.
    fn backup_settings(&self, data: &Value) -> Result<Value, Error> {
        let (settings, _) = migrate_config_data(
            &self.classes,
            data,
            &self.inputs.version,
            Environment::Supplies(&self.environment_settings()),
            true,
        )?;
        Ok(settings)
    }

    /// `revert_settings(backup_id)`: the settings of the backup `<stem>.<backup_id>` of the
    /// configuration file as runtime settings. Values the backup does not hold get their
    /// default if the configuration file holds another one, and devices the backup does not
    /// hold are removed. Values that only come from the environment stay.
    ///
    /// # Errors
    ///
    /// `FileNotFoundError` of a backup that is not there, `ValueError` of an invalid id or an
    /// invalid value in the backup, what reading it raises, what the setup raises; the
    /// settings then stay as they are.
    pub fn revert_settings(&mut self, backup_id: &str) -> Result<(), Error> {
        let Some(path) = self.config_file_path() else {
            return Err(raised(
                "AssertionError",
                "Configuration file path is not initialized",
            ));
        };
        let backup = with_suffix(&path.text, &format!(".{backup_id}"))?;
        if !self.files.exists(&backup)? {
            return Err(raised(
                "FileNotFoundError",
                format!("Configuration backup `{backup_id}` not found."),
            ));
        }
        let data = self.files.read_json(&backup)?;
        let (settings, groups) = self.scoped(|| self.reverted(&path.text, &data))?;
        // The backup replaces the settings of the file, so an unreadable file must not stop
        // it.
        let file_in_use = std::mem::replace(&mut self.file_in_use, false);
        let result = self.replace_runtime_settings(Value::Dict(settings), groups, false);
        if result.is_err() {
            self.file_in_use = file_in_use;
        }
        result
    }

    /// The runtime settings that take the configuration to a backup, and the groups they
    /// replace.
    fn reverted(&self, config_file: &str, data: &Value) -> Result<(Dict, Groups), Error> {
        let backup = self.backup_settings(data)?;
        let options = DumpOptions {
            exclude_none: true,
            exclude_defaults: true,
            exclude_computed_fields: true,
            ..DumpOptions::default()
        };
        let dumped = eos_pydantic::serialize::model_dump(&backup, &options)
            .map_err(|e| raised(e.class, e.message))?;
        let (Value::Dict(mut settings), Value::Model(backup), Value::Dict(data)) =
            (dumped, &backup, data)
        else {
            return Err(raised(
                "TypeError",
                "the settings of the backup are no model",
            ));
        };
        // Backup settings are runtime settings: they supersede environment and config file.
        // So do the defaults the backup names, and those of values only the file holds.
        add_named_values(&mut settings, backup, data, &[])?;
        let higher = self.environment_settings();
        let file = self.current_file_settings(config_file, &higher);
        let mut effective = file.clone();
        for source in &higher {
            effective = without_overridden(&effective, source);
        }
        if file.get_str("optimization").is_some() {
            effective.insert(
                Value::from("optimization"),
                Value::Dict(file_planning(&file, &higher)?),
            );
        }
        let mut groups = add_named_values(&mut settings, backup, &effective, &[])?;
        let settings = Value::Dict(settings);
        if groups.contains(&inverters()) && has_import_limit(&settings) {
            // Not the one of the inverters of the config file.
            groups.insert(import_limit());
        }
        match settings {
            Value::Dict(settings) => Ok((settings, groups)),
            _ => Ok((Dict::new(), groups)),
        }
    }

    /// `_current_file_settings(config_file)`: what a setup loads from the configuration file
    /// as it is now, empty if the setup falls back to the defaults. The file can have been
    /// saved or edited since the last setup.
    fn current_file_settings(&self, config_file: &str, higher: &[&Dict]) -> Dict {
        let load = || -> Result<Dict, Error> {
            let version = &self.inputs.version;
            let mut settings = self.files.read_json(config_file)?;
            // Only a file of another version is migrated: the migration adds fields that the
            // file does not name.
            let is_current = crate::base::attr(&settings, "general")
                .and_then(|general| crate::base::attr(general, "version"))
                .is_some_and(|v| py_eq(v, &Value::from(version.as_str())));
            if !is_current {
                settings = migrate_file_data(&self.classes, &settings, version, higher)?;
            }
            let Value::Dict(settings) = settings else {
                return Err(raised("AttributeError", "the settings are no object"));
            };
            let mut sources: Vec<Dict> = higher.iter().map(|&source| source.clone()).collect();
            sources.push(settings);
            let section = eosconfig::former_section(&sources);
            let settings = sources.pop().unwrap_or_default();
            let settings = eosconfig::loaded_source(&settings, section)
                .map_err(from_settings)?
                .into_inner();
            eos_devsettings::formersettings::convert_former_source(&settings).map_err(from_former)
        };
        load().unwrap_or_else(|error| {
            eos_log::debug!(
                "config.config",
                "No settings of the configuration file '{config_file}': {error}"
            );
            Dict::new()
        })
    }

    /// `list_backups()`: the backups next to the configuration file by id (their suffix),
    /// each with `date_time` (its modification time) and `version`, in the order of the
    /// folder.
    ///
    /// # Errors
    ///
    /// The `OSError` of the folder or a file, what `json.load` raises, `AttributeError` of
    /// a backup that is no object.
    pub fn list_backups(&self) -> Result<Dict, Error> {
        self.backup_inventory(false)
    }

    /// Check each backup through the restore decoder without applying its settings.
    /// Broken files do not hide the rest of the inventory.
    ///
    /// # Errors
    /// The configuration directory cannot be read.
    pub fn verified_backups(&self) -> Result<Dict, Error> {
        self.backup_inventory(true)
    }

    fn backup_inventory(&self, verify: bool) -> Result<Dict, Error> {
        let Some(path) = self.config_file_path() else {
            return Err(raised(
                "AssertionError",
                "Configuration file path is not initialized",
            ));
        };
        let base = path.text;
        let (folder, name) = match base.rfind('/') {
            Some(at) => (&base[..=at], &base[at + 1..]),
            None => ("", base.as_str()),
        };
        let stem = stem_of(name);
        let parent = eosconfig::parent(&PathObject::new(&base, true)).text;
        let entries =
            std::fs::read_dir(self.files.on_disk(&parent)).map_err(|e| os_error(&e, &parent))?;
        let mut result = Dict::new();
        for entry in entries {
            let entry = entry.map_err(|e| os_error(&e, &parent))?;
            let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let file = format!("{folder}{file_name}");
            let on_disk = self.files.on_disk(&file);
            let is_file = eos_settings::fs::is_file(&on_disk, std::ffi::OsStr::new(&file))
                .map_err(from_settings)?;
            if !is_file || stem_of(&file_name) != stem || file_name == name {
                continue;
            }
            let backup_id = suffix_of(&file_name).get(1..).unwrap_or("").to_owned();
            let data = match self.files.read_json(&file).and_then(|v| {
                if verify {
                    let Value::Dict(settings) = &v else {
                        return Err(value_error("Invalid backup"));
                    };
                    if let Some(general) = settings.get_str("general") {
                        let Value::Dict(fields) = general else {
                            return Err(value_error("Invalid backup metadata"));
                        };
                        if fields
                            .get_str("version")
                            .is_some_and(|version| version.as_str_like().is_none())
                        {
                            return Err(value_error("Invalid backup version"));
                        }
                    }
                    self.scoped(|| self.backup_settings(&v))?;
                }
                Ok(v)
            }) {
                Ok(data) => data,
                Err(_) if verify => {
                    result.insert(
                        Value::Str(backup_id),
                        Value::Dict(Dict::from_str_pairs(vec![(
                            "invalid".into(),
                            Value::Bool(true),
                        )])),
                    );
                    continue;
                }
                Err(e) => return Err(e),
            };
            let Value::Dict(data) = data else {
                return Err(raised(
                    "AttributeError",
                    format!("'{}' object has no attribute 'get'", data.type_name()),
                ));
            };
            let version = match data.get_str("general") {
                None => Value::from("unknown"),
                Some(Value::Dict(general)) => general
                    .get_str("version")
                    .cloned()
                    .unwrap_or_else(|| Value::from("unknown")),
                Some(other) => {
                    return Err(raised(
                        "AttributeError",
                        format!("'{}' object has no attribute 'get'", other.type_name()),
                    ));
                }
            };
            let mtime = std::fs::metadata(&on_disk)
                .and_then(|m| m.modified())
                .map_err(|e| os_error(&e, &file))?;
            let mtime = match mtime.duration_since(std::time::UNIX_EPOCH) {
                Ok(after) => after.as_secs_f64(),
                Err(before) => -before.duration().as_secs_f64(),
            };
            result.insert(
                Value::Str(backup_id),
                Value::Dict(Dict::from_str_pairs(vec![
                    (
                        "date_time".into(),
                        Value::from(self.host.storage_time(mtime).as_str()),
                    ),
                    ("version".into(), version),
                ])),
            );
        }
        Ok(result)
    }

    /// `get_nested_value(path)`: a current setting, or the effective value at a supported
    /// former path (the former optimizer, the device fields from before device profiles).
    ///
    /// # Errors
    ///
    /// `KeyError`, `IndexError` and `AttributeError` of a path that is not there, the
    /// errors of a device resolution.
    pub fn get_nested_value(&self, path: &str) -> Result<Value, Error> {
        self.scoped(|| self.get_nested_value_scoped(path))
    }

    fn get_nested_value_scoped(&self, path: &str) -> Result<Value, Error> {
        let path = eos_commonsettings::optimization::planning_setting_path(path.trim_matches('/'));
        match path.as_str() {
            "optimization/algorithm" => return Ok(Value::from("OHMRAKEL42")),
            "optimization/algorithms" => return Ok(Value::List(vec![Value::from("OHMRAKEL42")])),
            "optimization/genetic" => {
                let optimization = self.section("optimization").cloned().unwrap_or(Value::None);
                let mut result = Dict::new();
                for field in eos_commonsettings::optimization::FORMER_PLANNING_FIELDS {
                    let value = attribute(&optimization, field)?;
                    result.insert(Value::from(field), value);
                }
                return Ok(Value::Dict(result));
            }
            "optimization/genetic0" => {
                let optimization = self.section("optimization").cloned().unwrap_or(Value::None);
                return Ok(Value::Dict(Dict::from_str_pairs(vec![(
                    "penalties".into(),
                    attribute(&optimization, "penalties")?,
                )])));
            }
            _ => {}
        }
        let keys: Vec<&str> = path.split('/').collect();
        if let [devices, group, device_id, field] = keys.as_slice()
            && *devices == "devices"
        {
            let former = eos_devsettings::formersettings::former_field_names(group).contains(field);
            if former || (*group == "inverters" && *field == FORMER_IMPORT_LIMIT) {
                let device = eos_coremodel::pydantic::get_nested_value(
                    &self.instance,
                    &format!("devices/{group}/{device_id}"),
                )
                .map_err(|e| from_core(&e))?;
                if *field == FORMER_IMPORT_LIMIT {
                    let grid = self
                        .section("devices")
                        .and_then(|d| crate::base::attr(d, "grid_connection"))
                        .cloned()
                        .unwrap_or(Value::None);
                    return attribute(&grid, "import_limit_w");
                }
                let adjustment_field = former_adjustment_field(group, field);
                let adjustment = attribute(&device, "profile_adjustment")?;
                let configured = attribute(&adjustment, adjustment_field)?;
                if !matches!(configured, Value::None) {
                    return Ok(configured);
                }
                let Value::Model(instance) = &device else {
                    return Err(raised("AttributeError", "the device is no model"));
                };
                if *group == "inverters" {
                    return self.inverter_parameter(instance, field);
                }
                let key = if *field == "capacity_wh" {
                    "nominal_capacity_wh"
                } else {
                    field
                };
                return computed(instance, &format!("effective_{key}")).map_err(Error::Raised);
            }
        }
        eos_coremodel::pydantic::get_nested_value(&self.instance, &path).map_err(|e| from_core(&e))
    }

    /// `getattr(device.resolve_operating_parameters(), field)` of an inverter.
    fn inverter_parameter(&self, device: &ModelInstance, field: &str) -> Result<Value, Error> {
        let inverter = eos_devsettings::invertersettings::InverterDevice::new(
            device,
            Arc::clone(&self.sections.inverter_profiles),
        );
        let parameters = inverter
            .resolve_operating_parameters(None)
            .map_err(|e| raised(eos_numeric::PyException::class_name(&e), e.to_string()))?;
        let curve = |points: &[(f64, f64)]| {
            Value::List(
                points
                    .iter()
                    .map(|(x, y)| Value::Tuple(vec![Value::Float(*x), Value::Float(*y)]))
                    .collect(),
            )
        };
        Ok(match field {
            "max_power_w" => Value::Float(parameters.max_power_w),
            "max_ac_charge_power_w" => Value::Float(parameters.max_ac_charge_power_w),
            "ac_to_dc_efficiency" => Value::Float(parameters.ac_to_dc_efficiency),
            "dc_to_ac_efficiency" => Value::Float(parameters.dc_to_ac_efficiency),
            "dc_to_ac_efficiency_curve" => curve(&parameters.dc_to_ac_efficiency_curve),
            "ac_charge_limits_total_charge" => {
                Value::Bool(parameters.ac_charge_limits_total_charge)
            }
            other => {
                return Err(raised(
                    "AttributeError",
                    format!("'InverterOperatingParameters' object has no attribute '{other}'"),
                ));
            }
        })
    }

    /// `set_nested_value(path, value)`: a nested setting set and remembered as runtime
    /// setting. The paths of 0.4.0rc3 (the device fields from before device profiles, the
    /// GENETIC planning) are converted; the settings of the former search are checked, but
    /// change nothing.
    ///
    /// # Errors
    ///
    /// The errors of the path and of the validation (a `ValueError` with the
    /// `ValidationError` as its cause); the section stays as it was.
    pub fn set_nested_value(&mut self, path: &str, value: &Value) -> Result<(), Error> {
        self.set_nested(path, value, false, &|_| Ok(()))
    }

    /// Update a setting for REST and retain the validation cause for the 400 response.
    ///
    /// # Errors
    ///
    /// Returns the assignment's ValidationError directly so the handler can report
    /// locations and messages without disclosing rejected inputs.
    pub fn set_nested_value_detailed(&mut self, path: &str, value: &Value) -> Result<(), Error> {
        self.set_nested(path, value, true, &|_| Ok(()))
    }

    /// Run a tracked section's callback after assignment and before remembering
    /// the runtime setting, as in PydanticBaseModel.set_nested_value.
    ///
    /// # Errors
    /// Assignment or callback errors restore the section. The callback must
    /// restrict its assignments to the tracked section.
    pub fn set_nested_value_tracked(
        &mut self,
        path: &str,
        value: &Value,
        callback: &dyn Fn(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.set_nested(path, value, true, callback)
    }

    fn set_nested(
        &mut self,
        path: &str,
        value: &Value,
        detailed: bool,
        callback: &dyn Fn(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let keys: Vec<String> = path
            .trim_matches('/')
            .split('/')
            .map(str::to_owned)
            .collect();
        let rest = keys.get(1..).map(|k| k.join("/")).unwrap_or_default();
        if keys.first().is_some_and(|k| k == "optimization")
            && eos_commonsettings::optimization::former_search_settings()
                .iter()
                .any(|(known, _)| *known == rest)
        {
            return self.scoped(|| {
                eos_commonsettings::optimization::ignore_former_search_setting(&rest, value)
            });
        }
        if keys.len() == 2
            && keys[0] == "optimization"
            && (keys[1] == "genetic" || keys[1] == "genetic0")
        {
            if !matches!(value, Value::Dict(_)) {
                return Err(value_error(
                    "Expected an object for the former planning settings.",
                ));
            }
            let section = keys[1].as_str();
            let request = Value::Dict(Dict::from_str_pairs(vec![
                (
                    "algorithm".into(),
                    Value::from(section.to_uppercase().as_str()),
                ),
                (section.to_owned(), value.clone()),
            ]));
            let planning = self.scoped(|| {
                eos_commonsettings::optimization::client_optimization_settings(&request)
            })?;
            if truthy(&planning) {
                let update = Dict::from_str_pairs(vec![("optimization".into(), planning)]);
                self.merge_settings_from_dict(&update)?;
            }
            return Ok(());
        }
        let mut value = value.clone();
        if keys.len() == 1 && keys[0] == "optimization" {
            value = self.scoped(|| {
                eos_commonsettings::optimization::client_optimization_settings(&value)
            })?;
        }
        let path = eos_commonsettings::optimization::planning_setting_path(path);
        let direct = self
            .section("feedintariff")
            .and_then(|f| crate::base::attr(f, "direct_marketing_enabled"));
        let direct_marketing = uses_direct_marketing(&Value::Dict(Dict::new()), direct);
        let current = self.section("devices").cloned().unwrap_or(Value::None);
        let (path, value, import_limit_w) =
            convert_client_value(&path, &value, &Devices(&current), direct_marketing)
                .map_err(from_former)?;
        let section = path
            .trim_matches('/')
            .split('/')
            .next()
            .unwrap_or("")
            .to_owned();
        let previous = self.apply_nested_value(&path, &value, detailed, callback)?;
        let runtime = (self.runtime_settings.clone(), self.runtime_groups.clone());
        if !matches!(import_limit_w, Value::None) {
            self.set_nested(
                "devices/grid_connection/import_limit_w",
                &import_limit_w,
                detailed,
                &|_| Ok(()),
            )?;
        }
        let (setting, groups) = self.runtime_setting(&path)?;
        if let Err(error) = self.remember_setting(&setting, groups) {
            self.restore_section(&section, previous);
            (self.runtime_settings, self.runtime_groups) = runtime;
            return Err(error);
        }
        Ok(())
    }

    /// `_apply_nested_value(path, value)`: a nested value set in the model and counted as a
    /// settings change, without remembering it as runtime setting. Returns the changed
    /// section as it was before; if the value is not valid, the section stays as it was.
    fn apply_nested_value(
        &mut self,
        path: &str,
        value: &Value,
        detailed: bool,
        callback: &dyn Fn(&mut Self) -> Result<(), Error>,
    ) -> Result<Option<Value>, Error> {
        let section = section_of(path);
        let previous = self.section(section).cloned();
        let runtime = self.scoped_runtime();
        let instance = &mut self.instance;
        let store = &mut self.store;
        let result = eos_commonsettings::runtime::scoped(runtime, || {
            if detailed {
                eos_coremodel::pydantic::set_nested_value_detailed(instance, store, path, value)
            } else {
                eos_coremodel::pydantic::set_nested_value(instance, store, path, value)
                    .map_err(|e| from_core(&e))
            }
        });
        let result = result.and_then(|()| callback(self));
        // Also after a partly applied change.
        self.generation += 1;
        match result {
            Ok(()) => Ok(previous),
            Err(error) => {
                self.restore_section(section, previous);
                Err(error)
            }
        }
    }

    fn restore_section(&mut self, section: &str, previous: Option<Value>) {
        if let (Some(previous), Value::Model(instance)) = (previous, &mut self.instance) {
            instance.set_dict(section, previous);
        }
    }

    /// `add_to_nested_list(path, items)`: the items a configured list does not hold yet
    /// appended to it, as one change. The list is not remembered as runtime setting: a later
    /// change of it in a configuration source, e.g. the configuration file, still takes
    /// effect, and the caller adds the items again if it still needs them. Whether items were
    /// added.
    ///
    /// # Errors
    ///
    /// The errors of the path and of the validation; the configuration then stays as it was.
    pub fn add_to_nested_list(&mut self, path: &str, items: &[Value]) -> Result<bool, Error> {
        let mut list = match self.get_nested_value(path)? {
            Value::List(items) => items,
            other if !truthy(&other) => Vec::new(),
            other => {
                return Err(raised(
                    "TypeError",
                    format!("'{}' object is not iterable", other.type_name()),
                ));
            }
        };
        let missing: Vec<Value> = items
            .iter()
            .filter(|item| !list.iter().any(|known| py_eq(known, item)))
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(false);
        }
        list.extend(missing);
        self.apply_nested_value(path, &Value::List(list), false, &|_| Ok(()))?;
        Ok(true)
    }

    /// The setting at `path` as runtime settings, to survive the next setup, and the groups
    /// it replaces.
    fn runtime_setting(&self, path: &str) -> Result<(Value, Groups), Error> {
        let mut keys: Vec<String> = Vec::new();
        for key in path.trim_matches('/').split('/') {
            // List indices can not be expressed by the settings: remember the whole list.
            if !key.is_empty() && key.chars().all(eos_time::pystr::is_digit) {
                break;
            }
            keys.push(key.to_owned());
        }
        let mut known: Option<&Value> = Some(&self.runtime_settings);
        let mut known_is_model = false;
        let count = keys.len();
        for (position, key) in keys.iter().take(count.saturating_sub(1)).enumerate() {
            known = match known {
                Some(Value::Dict(dict)) => dict.get_str(key),
                _ => None,
            };
            if known.is_some_and(|k| settings_model_of(k).is_some()) {
                known_is_model = true;
                keys.truncate(position + 1);
                break;
            }
        }
        let setting = self.get_nested_value(&keys.join("/"))?;
        let setting = if settings_model_of(&setting).is_some() && !known_is_model {
            self.scoped(|| dump_set_fields(&setting))?
        } else if let Value::List(items) = &setting {
            let items = items
                .iter()
                .map(|item| {
                    if settings_model_of(item).is_some() {
                        self.scoped(|| dump_set_fields(item))
                    } else {
                        Ok(item.clone())
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            Value::List(items)
        } else {
            setting
        };
        let Some(last) = keys.last() else {
            return Err(raised("IndexError", "list index out of range"));
        };
        let mut runtime_setting = Value::Dict(Dict::from_str_pairs(vec![(last.clone(), setting)]));
        for key in keys.iter().rev().skip(1) {
            runtime_setting =
                Value::Dict(Dict::from_str_pairs(vec![(key.clone(), runtime_setting)]));
        }
        let set = self
            .scoped(|| eos_coremodel::pydantic::get_nested_value(&self.instance, path))
            .map_err(|e| from_core(&e))?;
        let parts: Vec<String> = path
            .trim_matches('/')
            .split('/')
            .map(str::to_owned)
            .collect();
        let mut groups = replaced_groups(&set, &parts);
        // None does not replace the limit of an inverter.
        groups.remove(&import_limit());
        if (self.runtime_groups.contains(&inverters()) || groups.contains(&inverters()))
            && has_import_limit(&runtime_setting)
        {
            // Set with or after the inverters: replaces their former one.
            groups.insert(import_limit());
        }
        Ok((runtime_setting, groups))
    }

    /// `_remember(setting, groups)`: a value that was set remembered as runtime setting.
    ///
    /// # Errors
    ///
    /// The `ValueError` of a later setup if other settings need a member that a replaced
    /// group does not hold any more, e.g. a heat source its thermal zone.
    fn remember_setting(&mut self, setting: &Value, groups: Groups) -> Result<(), Error> {
        use eos_coremodel::pydantic::deep_merge;
        let merged = deep_merge(&self.runtime_settings, setting).map_err(|e| from_core(&e))?;
        if groups.is_empty() {
            self.runtime_settings = merged;
            return Ok(());
        }
        // The former members make the difference between both configurations.
        let without = match &self.runtime_settings {
            Value::Dict(settings) => Value::Dict(without_groups(settings, &groups)),
            other => other.clone(),
        };
        let replaced = deep_merge(&without, setting).map_err(|e| from_core(&e))?;
        let all_groups: Groups = self.runtime_groups.union(&groups).cloned().collect();
        let before = self.settings_error(&merged, &self.runtime_groups)?;
        if let Some((error, missing)) = self.settings_error(&replaced, &all_groups)? {
            let new_reference = match &before {
                None => true,
                Some((_, known)) => !missing.is_subset(known),
            };
            if new_reference {
                return Err(error);
            }
            // Otherwise not valid with the former members either: others may follow.
        }
        self.runtime_settings = replaced;
        self.runtime_groups = all_groups;
        Ok(())
    }

    /// `_settings_error(runtime, groups)`: why a setup with other runtime settings would
    /// fail, with the references without a member that made it fail; `None` if it would not.
    ///
    /// # Errors
    ///
    /// An error of the setup that is no `ValueError`.
    fn settings_error(
        &self,
        runtime: &Value,
        groups: &Groups,
    ) -> Result<Option<(Error, BTreeSet<Reference>)>, Error> {
        let config_file = self.config_file_path();
        let empty = Dict::new();
        let attempt = Attempt {
            init: &empty,
            runtime,
            groups,
            require_valid_file: false,
            rejected: None,
            // If the file is unreadable now, try with its settings in use: they need the
            // members too.
            is_trial: true,
            content: None,
        };
        let mut state = self.file_state();
        let result = self.scoped(|| self.build_sources(attempt, &mut state));
        self.classes.context.set_config_file_path(config_file);
        match result {
            Ok(_) => Ok(None),
            Err(error) if is_value_error(&error) => {
                let missing = match &error {
                    Error::Validation(validation)
                        if validation.errors.iter().any(is_thermal_reference_error) =>
                    {
                        self.classes.context.missing_references()
                    }
                    _ => BTreeSet::new(),
                };
                Ok(Some((error, missing)))
            }
            Err(error) => Err(error),
        }
    }

    /// `jsonable_encoder(config)` before the secrets are masked: `model_dump(mode="json",
    /// by_alias=True)` with the computed fields, what `GET /v1/config` answers.
    ///
    /// # Errors
    ///
    /// The errors of the dump (a computed field that raises).
    pub fn to_json_data(&self) -> Result<Value, Error> {
        let options = DumpOptions {
            by_alias: true,
            ..DumpOptions::default()
        };
        self.scoped(|| eos_pydantic::serialize::model_dump_json_mode(&self.instance, &options))
            .map_err(|e| raised(e.class, e.message))
    }

    /// `jsonable_encoder(value)` of a value [`ConfigEos::get_nested_value`] returned.
    ///
    /// # Errors
    ///
    /// The errors of the dump.
    pub fn value_json_data(&self, value: &Value) -> Result<Value, Error> {
        // FastAPI encodes a bare temporal value itself. A model instead uses
        // Pydantic's JSON serializers (notably Z for UTC and the duration string).
        use eos_pydantic_time::objects::{as_datetime, as_duration, as_time};
        if let Some(dt) = as_datetime(value) {
            return dt
                .isoformat('T')
                .map(Value::Str)
                .map_err(|e| crate::error::from_time(&e));
        }
        if let Some(time) = as_time(value) {
            return time
                .isoformat()
                .map(Value::Str)
                .map_err(|e| crate::error::from_time(&e));
        }
        if let Some(duration) = as_duration(value) {
            return Ok(Value::Float(duration.total_seconds()));
        }
        self.scoped(|| eos_pydantic::serialize::to_jsonable_python(value))
            .map_err(|e| raised(e.class, e.message))
    }

    /// The path of the configuration file on disk, for the caller's own checks.
    #[must_use]
    pub fn config_file_on_disk(&self) -> Option<std::path::PathBuf> {
        self.config_file_path().map(|p| self.files.on_disk(&p.text))
    }

    /// The working folder relative names count from.
    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.inputs.cwd
    }
}

/// The adjustment field of a former device field (`FORMER_FIELDS[group][field][0]`).
fn former_adjustment_field<'a>(group: &str, field: &'a str) -> &'a str {
    match (group, field) {
        ("batteries" | "electric_vehicles", "capacity_wh") => "nominal_capacity_wh",
        ("batteries" | "electric_vehicles", "charging_efficiency") => "charge_efficiency",
        ("batteries" | "electric_vehicles", "discharging_efficiency") => "discharge_efficiency",
        ("inverters", "max_power_w") => "nominal_power_w",
        _ => field,
    }
}

/// `getattr(value, name)` of a model field or computed field.
fn attribute(value: &Value, name: &str) -> Result<Value, Error> {
    match value {
        Value::Model(instance) => match instance.get(name) {
            Some(field) => Ok(field.clone()),
            None => computed(instance, name).map_err(Error::Raised),
        },
        other => Err(raised(
            "AttributeError",
            format!("'{}' object has no attribute '{name}'", other.type_name()),
        )),
    }
}

/// What a setup knows of the configuration file. It starts from what the configuration
/// knows and takes its place only if the setup succeeds.
#[derive(Debug, Clone)]
struct FileState {
    /// `_config_file_load_error`.
    load_error: Option<String>,
    /// `_planning_block`.
    planning_block: Option<String>,
    /// `_config_file_content`.
    content: Option<Vec<u8>>,
    /// `_file_settings_loaded`: the settings of the file are loaded.
    settings_loaded: bool,
}

/// What a setup builds the settings from, next to the sources of the process.
#[derive(Clone, Copy)]
struct Attempt<'a> {
    /// The init settings.
    init: &'a Dict,
    /// `_runtime_settings`.
    runtime: &'a Value,
    /// `_runtime_groups`.
    groups: &'a Groups,
    /// `_require_valid_file`: a failed migration of the file is an error.
    require_valid_file: bool,
    /// `_rejected_file_error`: why the settings of the file are left out.
    rejected: Option<&'a str>,
    /// `_is_trial`: the settings are only tried.
    is_trial: bool,
    /// The content to take for that of the configuration file, which is then not read. It has
    /// the current version.
    content: Option<&'a [u8]>,
}

/// What a setup built: the instance and the settings of each source.
type Built = (Value, Vec<(String, Dict)>);

/// See [`ConfigEos::in_effect`].
fn settings_text(settings: &Value) -> Option<Arc<str>> {
    let options = DumpOptions {
        by_alias: true,
        exclude_computed_fields: true,
        ..DumpOptions::default()
    };
    let mut data = eos_pydantic::serialize::model_dump_json_mode(settings, &options).ok()?;
    if let Value::Dict(root) = &mut data
        && let Some(Value::Dict(general)) = root.get_mut(&Value::from("general"))
    {
        // EOS writes its own into each file.
        general.remove(&Value::from("version"));
    }
    // The file leaves an empty value out. It stands for a missing one, e.g. after the last
    // device was removed.
    mark_empty_lists(&mut data);
    let data = crate::configmigrate::remove_empty(data);
    let options = eos_coremodel::pyjson::DumpsOptions {
        sort_keys: true,
        ..eos_coremodel::pyjson::DumpsOptions::default()
    };
    let text = eos_coremodel::pyjson::dumps(&data, &options).ok()?;
    Some(text.into())
}

/// Marks the empty lists that EOS leaves out of the file although it takes them for something
/// else than missing ones: publish nothing instead of all, no horizon instead of the default one.
fn mark_empty_lists(settings: &mut Value) {
    fn mark(settings: Option<&mut Value>, names: &[&str]) {
        let Some(Value::Dict(settings)) = settings else {
            return;
        };
        for name in names {
            if let Some(value) = settings.get_mut(&Value::from(*name))
                && matches!(value, Value::List(items) if items.is_empty())
            {
                *value = Value::from("[]");
            }
        }
    }
    fn below<'a>(settings: &'a mut Value, name: &str) -> Option<&'a mut Value> {
        match settings {
            Value::Dict(settings) => settings.get_mut(&Value::from(name)),
            _ => None,
        }
    }
    let mqtt = below(settings, "adapter").and_then(|adapter| below(adapter, "mqtt"));
    mark(mqtt, &["solution_keys", "device_ids"]);
    if let Some(Value::List(planes)) =
        below(settings, "pvforecast").and_then(|pvforecast| below(pvforecast, "planes"))
    {
        for plane in planes {
            mark(Some(plane), &["userhorizon"]);
        }
    }
}

/// `_file_data(content)`: the data a configuration file holds, `None` if it can not be read.
fn file_data(content: &[u8]) -> Option<Value> {
    let text = eos_settings::json::decode_utf8(content).ok()?;
    match eos_settings::pyjson::loads(&text) {
        Ok(Value::None) | Err(_) => None,
        Ok(data) => Some(data),
    }
}

/// The decision of an automatic save.
enum Due {
    Nothing,
    /// The file was edited since EOS last read or saved it: its content.
    Edited(Vec<u8>),
    Save,
}

/// What became of an automatic save, see [`PendingSave::write`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Autosaved {
    /// The file already holds the configuration.
    Nothing,
    /// The file was edited and is kept.
    Edited,
    /// The file was written. Tell it with [`ConfigEos::autosaved`].
    Written,
}

/// An automatic save that needs no [`ConfigEos`]. It looks at the file only when it is
/// written.
pub struct PendingSave {
    files: Files,
    path: String,
    json: String,
    /// What a load of the written file gives.
    stored: Option<Arc<str>>,
    /// Since the last save.
    changed: bool,
    /// The file as EOS last read or saved it.
    known: Option<Vec<u8>>,
    /// The file that EOS creates if there is none.
    minimum: Vec<u8>,
    load_failed: bool,
    /// Why this configuration must not be saved.
    block: Option<String>,
}

impl PendingSave {
    /// [`ConfigEos::stored`] after the save.
    #[must_use]
    pub fn stored(&self) -> Option<&Arc<str>> {
        self.stored.as_ref()
    }

    /// Whether a load of the written file would give these settings, see
    /// [`ConfigEos::in_effect`]. False also for a text that EOS refuses to write.
    #[must_use]
    pub fn keeps(&self, settings: Option<&Arc<str>>) -> bool {
        self.block.is_none()
            && settings.is_some()
            && self.stored() == settings
            && crate::configmigrate::check_config_size(&self.path, self.json.len() as u64).is_ok()
    }

    fn due(&self) -> Result<Due, Error> {
        // `_is_new_minimum_file`: EOS creates the minimum file if there is none, so it is no
        // edit. Only the exact text counts: a user may write the same data to go back to the
        // defaults.
        let is_new_minimum = self
            .known
            .as_ref()
            .is_some_and(|known| *known != self.minimum)
            && self
                .files
                .read_bytes(&self.path)
                .is_ok_and(|content| content == self.minimum);
        if !self.changed && !is_new_minimum {
            return Ok(Due::Nothing);
        }
        if !is_new_minimum
            && let Some(known) = &self.known
            && self.files.exists(&self.path)?
        {
            let content = self.files.read_bytes(&self.path)?;
            if content != *known && is_edit(&content, known)? {
                return Ok(Due::Edited(content));
            }
        }
        if self.load_failed && !self.files.exists(&self.path)? {
            return Ok(Due::Nothing);
        }
        Ok(Due::Save)
    }

    /// The save. It can be repeated after an error.
    ///
    /// # Errors
    ///
    /// Those of [`ConfigEos::autosave`]. A file that EOS never read and that is no JSON object
    /// is kept: only [`ConfigEos::to_config_file`] makes a copy of it.
    pub fn write(&self) -> Result<Autosaved, Error> {
        match self.due()? {
            Due::Nothing => return Ok(Autosaved::Nothing),
            Due::Edited(_) => return Ok(Autosaved::Edited),
            Due::Save => {}
        }
        if let Some(block) = &self.block {
            return Err(value_error(block.clone()));
        }
        if self.known.is_none()
            && self.files.exists(&self.path)?
            && !matches!(
                file_data(&self.files.read_bytes(&self.path)?),
                Some(Value::Dict(_))
            )
        {
            return Err(value_error("The configuration file is not valid JSON."));
        }
        crate::configmigrate::check_config_size(&self.path, self.json.len() as u64)?;
        self.files.write_config_file(&self.path, &self.json)?;
        Ok(Autosaved::Written)
    }
}

/// Whether another content of the configuration file is an edit: the same data is none, e.g.
/// an editor added a line break at the end.
fn is_edit(content: &[u8], known: &[u8]) -> Result<bool, Error> {
    match (file_data(content), file_data(known)) {
        (Some(data), Some(known)) => Ok(!try_py_eq(&data, &known).map_err(Error::Raised)?),
        _ => Ok(true),
    }
}

/// The section a path starts with.
fn section_of(path: &str) -> &str {
    path.trim_matches('/').split('/').next().unwrap_or("")
}

/// Whether the cause of a validation error is a `ThermalReferenceError`.
fn is_thermal_reference_error(line: &eos_pydantic::errors::LineError) -> bool {
    line.kind.ctx.iter().any(
        |(_, value)| matches!(value, Value::Exception(e) if e.class == "ThermalReferenceError"),
    )
}

/// The position of the runtime settings in `CONFIG_EOS_SOURCES`.
const RUNTIME_SOURCE: usize = 1;

/// `remembered(name, source)` without the groups: the settings of a source with its former
/// fields converted, and as `_source_settings` keeps them, with the import limit where it
/// applies.
fn remembered_source(settings: &Dict) -> Result<(Dict, Dict), Error> {
    use eos_devsettings::formersettings::{convert_former_source, move_former_import_limit};
    // Each source on its own: its former fields take precedence like the new ones.
    let settings = convert_former_source(settings).map_err(from_former)?;
    let mut kept = settings.clone();
    if let Some(Value::Dict(devices)) = settings.get_str("devices") {
        let devices = match move_former_import_limit(devices) {
            Ok(Some(moved)) => moved,
            Ok(None) => devices.clone(),
            // Another source may override it. The combined settings are checked.
            Err(error) if error.class == "ValueError" => devices.clone(),
            Err(error) => return Err(from_former(error)),
        };
        kept.insert(Value::from("devices"), Value::Dict(devices));
    }
    Ok((settings, kept))
}

/// `with_former_import_limit(source)`: the import limit of inverters that were replaced at
/// runtime added to the runtime settings.
fn with_former_import_limit(
    settings: Dict,
    loaded: &[Dict],
    groups: &Groups,
) -> Result<Dict, Error> {
    if !groups.contains(&inverters()) || groups.contains(&import_limit()) {
        return Ok(settings); // The inverters still have it, or it was replaced
    }
    let Some(limit) = former_import_limit(loaded)? else {
        return Ok(settings);
    };
    let mut update = limit;
    for key in import_limit().into_iter().rev() {
        update = Value::Dict(Dict::from_str_pairs(vec![(key, update)]));
    }
    match merge_runtime_settings(&Value::Dict(settings), &update)? {
        Value::Dict(settings) => Ok(settings),
        _ => Ok(Dict::new()),
    }
}
