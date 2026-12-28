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

struct Paths {
    data: PathBuf,
    cache: Option<PathBuf>,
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
    folder: PyPath,
    fs: Fs,
    generation: u64,
}

// Exclusive creation tests the actual service account and mount.
pub(crate) fn writable(dir: &Path) -> bool {
    let path = dir.join(format!(".wattwerk-check-{}", std::process::id()));
    std::fs::File::create_new(&path).is_ok() && std::fs::remove_file(path).is_ok()
}
impl Installation {
    pub(crate) fn writable(&self) -> bool {
        writable(&self.fs.os_path(&self.folder))
    }
    /// Open stores without loading records. Register family updaters before
    /// the first load or scheduled pass. As in databaseabc.py, a backend
    /// open failure leaves persistence disabled until restart.
    ///
    /// # Errors
    ///
    /// Invalid settings and namespace metadata errors still propagate.
    pub fn open(c: &ConfigEos, cwd: &Path) -> Result<Self> {
        let paths = Paths::resolve(c)?;
        let settings = section(c, "database")?;
        let database = DatabaseStore::configured(&paths.data, settings)
            .or_else(|_| DatabaseStore::disabled(&paths.data, settings))?;
        let mut measurement = eos_config::measurement::create(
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
            generation: c.settings_generation(),
        })
    }

    pub(crate) fn status(&self, c: &ConfigEos) -> serde_json::Value {
        let requested = text(c, "database/provider").unwrap_or_else(|| "NoDB".into());
        let enabled = self.measurement.sequence.db_enabled();
        let folder_changed = Paths::resolve(c).map_or(true, |p| {
            p.data.as_os_str().as_encoded_bytes() != self.folder.as_bytes()
        });
        serde_json::json!({"active":if enabled{"SQLite"}else{"measurement.json"},"requested":requested,
            "restart_required":folder_changed || enabled!=(requested=="SQLite"),"folder_changed":folder_changed,
            "pending":self.measurement.sequence.pending_writes()+self.prediction.pending_writes()})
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

    /// Lets other threads save the measurement file and the cache index.
    pub(crate) fn saves_without_owner(
        &self,
        checkpoint: &crate::checkpoint::Checkpoint,
        cache: impl Fn() -> bool + Send + Sync + 'static,
    ) -> std::io::Result<()> {
        checkpoint.install(self.fs.clone(), self.folder.clone(), Box::new(cache))
    }

    /// Refresh live settings. A new database location or enablement applies
    /// at startup, keeping every pending write on its original connection.
    ///
    /// # Errors
    ///
    /// Reports invalid channel, cache or database settings.
    pub fn refresh(&mut self, c: &ConfigEos) -> Result<()> {
        if self.generation == c.settings_generation() {
            return Ok(());
        }
        let paths = Paths::resolve(c)?;
        let settings = section(c, "database")?;
        let configure_measurement = eos_config::measurement::prepare(c)?;
        let timezone = c
            .get_nested_value("general/timezone")
            .map_err(DataError::from_model)?
            .as_str_like()
            .map(str::to_owned);
        self.database.reconfigure(settings)?;
        paths.set_cache(&self.cache);
        let common = self.database.sequence_settings(timezone);
        self.prediction.apply_settings(c, &common);
        configure_measurement(&mut self.measurement, common);
        self.generation = c.settings_generation();
        Ok(())
    }
}
