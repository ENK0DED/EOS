//! `devices/devices.py`: status reports between runs. Settings live in eos-devsettings.

use crate::{Error, Result};
use eos_coremodel::pydantic::pydantic_base_model;
use eos_devsettings::common::{field, instance, int_of};
use eos_emplan::emplan::plan::resource_status;
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::DateTime;
use std::collections::HashMap;

/// `ResourceKey`: an actuator ID of None and an empty ID are distinct.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct ResourceKey {
    /// ID of the resource.
    pub resource_id: String,
    /// Optional actuator.
    pub actuator_id: Option<String>,
}
impl ResourceKey {
    /// `ResourceKey.as_tuple`.
    #[must_use]
    pub fn as_tuple(&self) -> (&str, Option<&str>) {
        (&self.resource_id, self.actuator_id.as_deref())
    }
}

// WAITING (eos-cache): CacheFileStore creates a w+ .json file and looks it up by key.
/// File operations needed by `ResourceRegistry.save/load`.
pub trait RegistryCache {
    /// Replace the file, truncating any previous content.
    ///
    /// # Errors
    /// The cache write failed.
    fn replace(&mut self, key: &str, text: &str) -> Result<()>;
    /// Read the cached JSON if present.
    ///
    /// # Errors
    /// The cache lookup failed.
    fn read(&self, key: &str) -> Result<Option<String>>;
}

const KEY: &str = "resource_registry";

/// `ResourceRegistry` owned by the EMS. The clock comes from the caller.
pub struct ResourceRegistry {
    /// Record history as well as the latest status.
    pub keep_history: bool,
    /// Python slice limit. Zero keeps all records.
    pub history_size: i64,
    latest: HashMap<ResourceKey, Value>,
    history: HashMap<ResourceKey, Vec<(DateTime, Value)>>,
}

impl Default for ResourceRegistry {
    fn default() -> Self {
        Self::new(false, 100)
    }
}
impl ResourceRegistry {
    /// Start with empty status maps.
    #[must_use]
    pub fn new(keep_history: bool, history_size: i64) -> Self {
        Self {
            keep_history,
            history_size,
            latest: HashMap::new(),
            history: HashMap::new(),
        }
    }

    /// `update_status`: remember a report with its transition time or the observation time.
    ///
    /// # Errors
    /// A report outside the ResourceStatus union.
    pub fn update_status(
        &mut self,
        key: ResourceKey,
        status: &Value,
        now: &DateTime,
    ) -> Result<()> {
        let status =
            TypeAdapter::new(&resource_status()).validate_python(status, Default::default())?;
        if self.keep_history {
            let time = instance(&status)
                .and_then(|s| as_datetime(field(s, "transition_timestamp")))
                .unwrap_or(now);
            let records = self.history.entry(key.clone()).or_default();
            if records.len() >= 1_000_000 {
                return Err(Error::undefined("resource history exceeds supported size"));
            }
            records.push((time.clone(), status.clone()));
            let remove = match self.history_size {
                0 => 0,
                n if n > 0 => records.len().saturating_sub(n as usize),
                n => (n.unsigned_abs() as usize).min(records.len()),
            };
            records.drain(..remove);
        }
        self.latest.insert(key, status);
        Ok(())
    }

    /// `status_latest`.
    #[must_use]
    pub fn status_latest(&self, key: &ResourceKey) -> Option<&Value> {
        self.latest.get(key)
    }
    /// `status_exists`.
    #[must_use]
    pub fn status_exists(&self, key: &ResourceKey) -> bool {
        self.latest.contains_key(key)
    }
    /// `status_history`.
    ///
    /// # Errors
    /// History tracking is disabled.
    pub fn status_history(&self, key: &ResourceKey) -> Result<&[(DateTime, Value)]> {
        if !self.keep_history {
            return Err(Error::new("RuntimeError", "History tracking is disabled."));
        }
        Ok(self.history.get(key).map_or(&[], Vec::as_slice))
    }

    /// `model_dump_json(indent=4)` of the reference.
    ///
    /// # Errors
    /// Python converts a ResourceKey to a dict, which cannot key a dict.
    pub fn dump(&self) -> Result<String> {
        if !self.latest.is_empty() || !self.history.is_empty() {
            return Err(Error::new("TypeError", "unhashable type: 'dict'"));
        }
        Ok(format!(
            "{{\n    \"keep_history\": {},\n    \"history_size\": {},\n    \"latest\": {{}},\n    \"history\": {{}}\n}}",
            self.keep_history, self.history_size
        ))
    }

    /// Write the registry to the resource registry cache file.
    ///
    /// # Errors
    /// Serialization or cache errors.
    pub fn save(&self, cache: &mut dyn RegistryCache) -> Result<()> {
        cache.replace(KEY, &self.dump()?)
    }

    /// `load` leaves the previous registry unchanged on a malformed file.
    /// Returns the diagnostic for the caller to log.
    ///
    /// # Errors
    /// The cache lookup failed.
    pub fn load(&mut self, cache: &dyn RegistryCache) -> Result<Option<String>> {
        let Some(text) = cache.read(KEY)? else {
            return Ok(None);
        };
        match Self::decode(&text) {
            Ok(loaded) => {
                *self = loaded;
                Ok(None)
            }
            Err(e) => Ok(Some(format!("Can not load resource registry: {e}"))),
        }
    }

    fn decode(text: &str) -> Result<Self> {
        // JSON object keys are strings. None can validate as a ResourceKey.
        let empty = || Field::factory("dict", || Value::Dict(Dict::new()));
        let class = pydantic_base_model("ResourceRegistry")
            .field(
                "keep_history",
                Type::Bool,
                Field::default(Value::Bool(false)),
            )
            .field("history_size", Type::Int, Field::default(Value::from(100)))
            .field("latest", Type::bare_dict(), empty())
            .field("history", Type::bare_dict(), empty())
            .build();
        let data = eos_coremodel::pyjson::loads(text)?;
        let value = eos_pydantic::model::model_validate(&class, &data, None)?;
        let model = instance(&value).ok_or_else(|| Error::value("Expected registry"))?;
        for name in ["latest", "history"] {
            if !matches!(field(model,name),Value::Dict(d) if d.is_empty()) {
                return Err(Error::value("Invalid resource key"));
            }
        }
        Ok(Self::new(
            matches!(field(model, "keep_history"), Value::Bool(true)),
            int_of(field(model, "history_size")).ok_or_else(|| Error::undefined("history size"))?,
        ))
    }
}
