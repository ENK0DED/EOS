//! Live state shared between the service endpoints and the scheduled jobs.

use crate::admin::Stores;
use eos_cache::{
    coreabc::{ConfigInit, Global, Registry},
    filestore::register_cache_path,
};
use eos_config::{config::ConfigEos, general::path_of};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::{DataError, Result, measurement::Measurement, store::DatabaseStore};
use eos_prediction::Prediction;
use eos_pydantic::value::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Resolve a string or host name from the current configuration.
pub fn text(config: &ConfigEos, key: &str) -> Option<String> {
    let v = config.get_nested_value(key).ok()?;
    (!matches!(v, Value::None)).then(|| v.str())
}

/// Resolve an optional port or integer setting.
pub fn integer(config: &ConfigEos, key: &str) -> Option<i64> {
    match config.get_nested_value(key).ok()? {
        Value::Int(n) => n.as_i64(),
        _ => None,
    }
}

fn section<'a>(config: &'a ConfigEos, key: &str) -> Result<&'a Value> {
    config
        .section(key)
        .ok_or_else(|| DataError::runtime(format!("Missing {key} settings")))
}

#[derive(PartialEq)]
struct Paths {
    data: PathBuf,
    cache: Option<PathBuf>,
    provider: Option<String>,
}

impl Paths {
    fn resolve(c: &ConfigEos) -> Result<Self> {
        let data = path_of(Some(
            &c.get_nested_value("general/data_folder_path")
                .map_err(DataError::from_model)?,
        ))
        .ok_or_else(|| DataError::value("Missing data folder"))?;
        let cache = eos_cache::cachesettings::path(
            section(c, "cache")?,
            &eos_cache::cachesettings::General {
                home_assistant_addon: matches!(
                    c.get_nested_value("general/home_assistant_addon"),
                    Ok(Value::Bool(true))
                ),
                data_folder_path: Some(data.text.clone()),
            },
        )
        .map_err(|error| DataError::runtime(error.to_string()))?;
        Ok(Self {
            data: data.text.into(),
            cache: path_of(cache.as_ref()).map(|p| p.text.into()),
            provider: text(c, "database/provider"),
        })
    }

    fn set_cache(&self, registry: &Registry) {
        let folder = self.cache.clone();
        register_cache_path(registry, Arc::new(move |_| Ok(folder.clone())));
    }
}

/// One set of provider stores per installation. The sequences stay alive when
/// settings change, including channels for which there is no database.
pub struct Installation {
    /// Active measurement channels and historical records.
    pub measurement: Measurement,
    /// Forecast updates and queries share these sequences.
    pub prediction: Prediction,
    /// Provider request cache and planning state.
    pub cache: Arc<Registry>,
    pub(crate) database: DatabaseStore,
    paths: Paths,
    folder: PyPath,
    fs: Fs,
    generation: u64,
}

impl Installation {
    /// Open stores without loading records. Register family updaters before
    /// the first load or scheduled pass. As in databaseabc.py, a backend
    /// open failure leaves persistence disabled until settings change.
    ///
    /// # Errors
    ///
    /// Invalid settings and namespace metadata errors still propagate.
    pub fn open(c: &ConfigEos, cwd: &Path) -> Result<Self> {
        let mut paths = Paths::resolve(c)?;
        let settings = section(c, "database")?;
        let database = DatabaseStore::configured(&paths.data, settings).or_else(|_| {
            paths.provider = None;
            DatabaseStore::disabled(&paths.data, settings)
        })?;
        let mut measurement = eos_measurementrest::create(
            c,
            database.sequence_settings(text(c, "general/timezone")),
        )?;
        if let Some(store) = database.store("Measurement")? {
            measurement.sequence = measurement.sequence.with_store(store);
        }
        let prediction = Prediction::with_stores(c, |id| database.store(id))?;
        let cache = Arc::new(Registry::new());
        // The registry needs only a handle to the current cache folder. ConfigEos
        // belongs to the owner thread and must not be shared with cache workers.
        let root = paths.data.clone();
        cache.register(
            Global::Config,
            Arc::new(move |_| Ok(Arc::new(root.clone()))),
        );
        cache
            .get_config(&ConfigInit::Bool(true))
            .map_err(|e| DataError::runtime(e.to_string()))?;
        paths.set_cache(&cache);
        Ok(Self {
            measurement,
            prediction,
            cache,
            database,
            folder: PyPath::new(paths.data.as_os_str().as_encoded_bytes()),
            fs: Fs::new(cwd),
            paths,
            generation: c.settings_generation(),
        })
    }

    /// Borrow the active stores in the order expected by the lifecycle operations.
    pub fn stores(&mut self) -> Stores<'_> {
        Stores {
            cache: &self.cache,
            measurement: &mut self.measurement,
            prediction: &mut self.prediction,
            fs: &self.fs,
            folder: Some(&self.folder),
        }
    }

    /// Update provider classes and storage after a settings change. A change of
    /// backend flushes the old stores and retains the in-memory observations.
    ///
    /// # Errors
    ///
    /// Reports validation and storage failures. The generation advances only
    /// after all affected sequences have been updated.
    pub fn refresh(&mut self, c: &ConfigEos) -> Result<()> {
        if self.generation == c.settings_generation() {
            return Ok(());
        }
        let paths = Paths::resolve(c)?;
        let settings = section(c, "database")?;
        let (channels, keys) = eos_measurementrest::settings(c)?;
        let configure_measurement = Measurement::prepare_reconfigure(channels, &keys)?;
        let timezone = c
            .get_nested_value("general/timezone")
            .map_err(DataError::from_model)?
            .as_str_like()
            .map(str::to_owned);
        let storage = self.refresh_storage(&paths, settings);
        // Keep the active store and its retention settings on failure. Channel
        // definitions, presence keys, timezone and cache are independent.
        paths.set_cache(&self.cache);
        let common = self.database.sequence_settings(timezone);
        self.prediction.apply_settings(c, &common);
        configure_measurement(&mut self.measurement, common);
        storage?;
        self.paths = paths;
        self.generation = c.settings_generation();
        Ok(())
    }

    fn refresh_storage(&mut self, paths: &Paths, settings: &Value) -> Result<()> {
        if self.paths.data != paths.data || self.paths.provider != paths.provider {
            let database = DatabaseStore::configured(&paths.data, settings)?;
            self.stores().save()?;
            let commit_measurement = self
                .measurement
                .sequence
                .prepare_store(database.store("Measurement")?)?;
            self.prediction.replace_stores(|id| database.store(id))?;
            // Every fallible operation is complete. Commit the remaining
            // bindings on the owner thread before the next request or job.
            commit_measurement();
            self.database = database;
            self.folder = PyPath::new(paths.data.as_os_str().as_encoded_bytes());
        } else {
            self.database.reconfigure(settings)?;
        }
        Ok(())
    }
}
