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

use std::path::Path;
use std::sync::Arc;

use eos_commonsettings::runtime::{Runtime, SettingsConfig};
use eos_coremodel::pydantic::{DumpArgs, PrivateStore};
use eos_devsettings::formersettings::{
    CurrentDevices, FORMER_IMPORT_LIMIT, convert_client_devices, convert_client_value,
    is_former_version, uses_direct_marketing,
};
use eos_pydantic::ext::PathObject;
use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::DumpOptions;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value, py_eq};
use eos_settings::eosconfig;
use eos_settings::settings::{self as settings_mod, InitArgs};

use crate::base::computed;
use crate::classes::{Classes, Sections, classes};
use crate::configmigrate::{
    Files, migrate_config_data, migrate_config_file, migrate_file_data, remove_empty,
    settings_json_data, truthy,
};
use crate::error::{Error, from_core, from_former, from_settings, os_error, raised, value_error};
use crate::general::Context;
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
    /// `_source_settings`, by source name.
    source_settings: Vec<(String, Dict)>,
    /// `_built_settings_data`.
    built_settings_data: Value,
    /// `_config_file_load_error`.
    load_error: Option<String>,
    /// `_planning_block`.
    planning_block: Option<String>,
    /// `_config_autosave`.
    autosave: String,
    /// `_settings_generation`.
    generation: u64,
}

/// `SettingsBaseModel.config` as the models read it: the `general` section of the
/// configuration.
struct GeneralOf(Value);

impl SettingsConfig for GeneralOf {
    fn data_folder_path(&self) -> Option<std::path::PathBuf> {
        crate::general::path_of(crate::base::attr(&self.0, "data_folder_path"))
            .map(|path| path.text.into())
    }

    fn data_output_path(&self) -> Result<Value, PyErrorValue> {
        match &self.0 {
            Value::Model(general) => Ok(crate::general::data_output_path(general)),
            _ => Err(PyErrorValue {
                class: "AttributeError".into(),
                message: "'ConfigEOS' object has no attribute 'general'".into(),
            }),
        }
    }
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

fn settings_model_of(value: &Value) -> Option<&ModelInstance> {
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
    /// A configuration file that can not be read is no error: the configuration falls back
    /// to the defaults (see [`ConfigEos::load_error`]).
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
            source_settings: Vec::new(),
            built_settings_data: Value::None,
            load_error: None,
            planning_block: None,
            autosave: String::new(),
            generation: 0,
        };
        config.setup(init)?;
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

    /// `_setup(**init)`: the settings built again from all sources.
    fn setup(&mut self, init: &Dict) -> Result<(), Error> {
        self.generation += 1;
        let planning_block = self.planning_block.clone();
        let load_error = self.load_error.clone();
        let source_settings = self.source_settings.clone();
        let built = self.scoped(|| self.build(init));
        let built = match built {
            Ok(built) => built,
            Err((error, state)) => {
                self.apply_file_state(state);
                // `planning_block or ConfigEOS._planning_block`, the same of the load error.
                if planning_block.as_deref().is_some_and(|b| !b.is_empty()) {
                    self.planning_block = planning_block;
                }
                if load_error.as_deref().is_some_and(|e| !e.is_empty()) {
                    self.load_error = load_error;
                }
                self.source_settings = source_settings;
                return Err(error);
            }
        };
        self.apply_file_state(built.file_state);
        for (name, settings) in built.remembered {
            self.remember(&name, settings);
        }
        self.instance = built.instance;
        self.store = PrivateStore::new();
        self.built_settings_data = self.settings_data()?;
        Ok(())
    }

    fn apply_file_state(&mut self, state: FileState) {
        if let Some(error) = state.load_error {
            self.load_error = error;
        }
        if let Some(block) = state.planning_block {
            self.planning_block = block;
        }
    }

    /// `lazy_file_settings()`: the settings of the configuration file, migrated first.
    fn file_settings(&self, state: &mut FileState) -> Result<Dict, Error> {
        state.load_error = Some(None);
        let Some(config_file) = self.classes.context.config_file_path() else {
            return Err(raised("RuntimeError", "Config file path not set."));
        };
        let config_file = config_file.text;
        let mut settings = Dict::new();
        let mut error: Option<String> = None;
        let result = (|| -> Result<(), Error> {
            let backup = with_suffix(&config_file, &format!(".{}", self.host.timestamp()))?;
            if migrate_config_file(
                &self.classes,
                &self.files,
                &config_file,
                &backup,
                &self.inputs.version,
            )? {
                // JsonConfigSettingsSource for the single, resolved file. Read it
                // through the same bounded reader as migration and backup restore.
                let class = &self.classes.config_eos;
                let mut values = Dict::new();
                eos_settings::json::dict_update(&mut values, self.files.read_json(&config_file)?)
                    .map_err(from_settings)?;
                let source = eos_settings::base::InitSettingsSource::new(
                    &class.model,
                    class.config.case_sensitive,
                    &values,
                    class.config.nested_model_default_partial_update,
                )
                .map_err(from_settings)?;
                settings = source.call().map_err(from_settings)?.into_inner();
                state.planning_block = Some(None);
            } else {
                error = Some("the file could not be read or migrated".into());
                let config_data = self.files.read_json(&config_file)?;
                state.planning_block = Some(Some(
                    "The configuration file could not be migrated, see the log. EOS does not \
                     plan and keeps the file. Correct the file and restart EOS."
                        .into(),
                ));
                if let Value::Dict(migrated) =
                    migrate_file_data(&self.classes, &config_data, &self.inputs.version)?
                {
                    settings = migrated;
                }
                state.planning_block = Some(None);
            }
            Ok(())
        })();
        if let Err(raised) = result {
            error = Some(raised.to_string());
        }
        if let Some(error) = &error {
            eos_commonsettings::runtime::log(
                "ERROR",
                &format!("Error reading config file '{config_file}': {error}."),
            );
        }
        state.load_error = Some(error);
        Ok(settings)
    }

    /// The settings of the sources and the instance validated from them.
    fn build(&self, init: &Dict) -> Result<Built, (Error, FileState)> {
        let mut state = FileState::default();
        let result = self.build_sources(init, &mut state);
        match result {
            Ok((instance, remembered)) => Ok(Built {
                instance,
                remembered,
                file_state: state,
            }),
            Err(error) => Err((error, state)),
        }
    }

    fn build_sources(
        &self,
        init: &Dict,
        state: &mut FileState,
    ) -> Result<(Value, Vec<(String, Dict)>), Error> {
        let class = &self.classes.config_eos;
        let inputs = settings_mod::Inputs {
            environ: &self.inputs.environ,
            cwd: &self.inputs.cwd,
        };
        let args = InitArgs {
            values: init.clone(),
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
        let runtime = match &self.runtime_settings {
            Value::Dict(settings) => settings.clone(),
            _ => Dict::new(),
        };
        let env = call(1)?;
        let dotenv = Dict::new();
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
        let file = self.file_settings(state)?;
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
        for ((_, name), settings) in eosconfig::CONFIG_EOS_SOURCES.iter().zip(&loaded) {
            let settings = eosconfig::loaded_source(settings, section)
                .map_err(from_settings)?
                .into_inner();
            let settings = match name {
                None => settings,
                Some(name) => {
                    let settings =
                        eos_devsettings::formersettings::convert_former_source(&settings)
                            .map_err(from_former)?;
                    let mut kept = settings.clone();
                    if let Some(Value::Dict(devices)) = settings.get_str("devices") {
                        let devices =
                            match eos_devsettings::formersettings::move_former_import_limit(devices)
                            {
                                Ok(Some(moved)) => moved,
                                Ok(None) => devices.clone(),
                                Err(error) if error.class == "ValueError" => devices.clone(),
                                Err(error) => return Err(from_former(error)),
                            };
                        kept.insert(Value::from("devices"), Value::Dict(devices));
                    }
                    remembered.push(((*name).to_owned(), kept));
                    settings
                }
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
        let mut data = self.scoped(|| settings_json_data(&self.instance))?;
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
    /// `ValueError` of a planning block (the file could not be migrated), the `OSError` of
    /// the copy or the write.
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
        if self.load_error.is_some() && self.files.exists(&path)? {
            let (folder, name) = match path.rfind('/') {
                Some(at) => (&path[..=at], &path[at + 1..]),
                None => ("", path.as_str()),
            };
            let unreadable = format!(
                "{folder}{}.unreadable.{}",
                stem_of(name),
                self.host.timestamp()
            );
            self.files.copy2(&path, &unreadable)?;
        }
        eos_coremodel::persistence::replace(&self.files.on_disk(&path), config_json.as_bytes())
            .map_err(|e| os_error(&e, &path))?;
        self.load_error = None;
        Ok(())
    }

    /// `autosave()`: the configuration saved if the save mode is `AUTOMATIC` and it changed
    /// since the last automatic save; never while the configuration file could not be
    /// loaded.
    ///
    /// # Errors
    ///
    /// Those of [`ConfigEos::to_config_file`].
    pub fn autosave(&mut self) -> Result<(), Error> {
        let automatic = match self
            .section("general")
            .and_then(|g| crate::base::attr(g, "config_save_mode"))
        {
            Some(Value::Enum(member)) => member.name() == "AUTOMATIC",
            Some(Value::Str(text)) => text == "AUTOMATIC",
            _ => false,
        };
        if !automatic || self.load_error.is_some() {
            return Ok(());
        }
        let config = self.to_config_json()?;
        if config != self.autosave {
            self.to_config_file()?;
            self.autosave = config;
        }
        Ok(())
    }

    /// `update()`: all settings built again from their sources.
    ///
    /// # Errors
    ///
    /// What the setup raises; the previous settings stay in use.
    pub fn update(&mut self) -> Result<(), Error> {
        self.setup(&Dict::new())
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
        let previous = self.runtime_settings.clone();
        self.runtime_settings = self.scoped(|| merge_runtime_settings(&previous, &data))?;
        if let Err(error) = self.setup(&Dict::new()) {
            self.runtime_settings = previous;
            return Err(error);
        }
        Ok(())
    }

    /// `reset_settings()`: the runtime settings dropped, the settings built again from the
    /// environment, the configuration file and the defaults.
    ///
    /// # Errors
    ///
    /// What the setup raises; the runtime settings then stay in use.
    pub fn reset_settings(&mut self) -> Result<(), Error> {
        self.replace_runtime_settings(Value::Dict(Dict::new()))
    }

    fn replace_runtime_settings(&mut self, settings: Value) -> Result<(), Error> {
        let previous = std::mem::replace(&mut self.runtime_settings, settings);
        if let Err(error) = self.setup(&Dict::new()) {
            self.runtime_settings = previous;
            return Err(error);
        }
        Ok(())
    }

    /// `revert_settings(backup_id)`: the settings of the backup `<stem>.<backup_id>` of the
    /// configuration file as runtime settings.
    ///
    /// # Errors
    ///
    /// `ValueError` of a backup that is not there or of an invalid id, what reading and
    /// migrating it raises, what the setup raises.
    pub fn revert_settings(&mut self, backup_id: &str) -> Result<(), Error> {
        let Some(path) = self.config_file_path() else {
            return Err(raised(
                "AssertionError",
                "Configuration file path is not initialized",
            ));
        };
        let backup = with_suffix(&path.text, &format!(".{backup_id}"))?;
        if !self.files.exists(&backup)? {
            return Err(value_error(format!(
                "Configuration backup `{backup_id}` not found."
            )));
        }
        let data = self.files.read_json(&backup)?;
        let settings = self.scoped(|| -> Result<Value, Error> {
            let (settings, _) = migrate_config_data(&self.classes, &data, &self.inputs.version)?;
            let options = DumpOptions {
                exclude_none: true,
                exclude_defaults: true,
                exclude_computed_fields: true,
                ..DumpOptions::default()
            };
            eos_pydantic::serialize::model_dump(&settings, &options)
                .map_err(|e| raised(e.class, e.message))
        })?;
        self.replace_runtime_settings(settings)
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
                    self.scoped(|| migrate_config_data(&self.classes, &v, &self.inputs.version))?;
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
        let previous = self.section(&section).cloned();
        let result = {
            let runtime = self.scoped_runtime();
            let instance = &mut self.instance;
            let store = &mut self.store;
            eos_commonsettings::runtime::scoped(runtime, || {
                if detailed {
                    eos_coremodel::pydantic::set_nested_value_detailed(
                        instance, store, &path, &value,
                    )
                } else {
                    eos_coremodel::pydantic::set_nested_value(instance, store, &path, &value)
                        .map_err(|e| from_core(&e))
                }
            })
        };
        let result = result.and_then(|()| callback(self));
        self.generation += 1;
        if let Err(error) = result {
            if let (Some(previous), Value::Model(instance)) = (previous, &mut self.instance) {
                instance.set_dict(&section, previous);
            }
            return Err(error);
        }
        if !matches!(import_limit_w, Value::None) {
            self.set_nested(
                "devices/grid_connection/import_limit_w",
                &import_limit_w,
                detailed,
                &|_| Ok(()),
            )?;
        }
        self.remember_runtime_setting(&path)
    }

    /// The tail of `set_nested_value`: the setting at `path` remembered as runtime setting,
    /// so that it survives the next setup.
    fn remember_runtime_setting(&mut self, path: &str) -> Result<(), Error> {
        let mut keys: Vec<String> = Vec::new();
        for key in path.trim_matches('/').split('/') {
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
        self.runtime_settings =
            eos_coremodel::pydantic::deep_merge(&self.runtime_settings, &runtime_setting)
                .map_err(|e| from_core(&e))?;
        Ok(())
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

/// The settings files and the file state the setup changes.
#[derive(Debug, Default)]
struct FileState {
    /// `Some(new)` where `_config_file_load_error` was set.
    load_error: Option<Option<String>>,
    /// `Some(new)` where `_planning_block` was set.
    planning_block: Option<Option<String>>,
}

/// What a setup built.
struct Built {
    instance: Value,
    remembered: Vec<(String, Dict)>,
    file_state: FileState,
}
