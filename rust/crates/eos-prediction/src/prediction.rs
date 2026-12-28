//! `prediction.py:Prediction`. Registry lifetime and update lifetime are independent.

use crate::predictionabc::{Window, integer};
use crate::registry::{self, GROUPS, historic_hours_min, selected};
use eos_cache::coreabc::Registry;
use eos_config::{base::attr, config::ConfigEos};
use eos_data::{
    DataError, Result,
    container::DataContainer,
    import::Frame,
    measurement::Measurement,
    provider::{DataProvider, Provider, ProviderBase},
    sequence::{DataSequence, SequenceSettings, SeriesQuery},
    series::{Column, Series},
    store::RecordStore,
};
use eos_pvfeed::{akkudoktor, records::forecast_slots};
use eos_pydantic::value::Value;
use eos_requests::Transport;
use eos_time::datetime::DateTime;
use std::collections::BTreeMap;

/// Services borrowed for a single update pass.
pub struct Inputs<'a> {
    /// Current validated settings.
    pub config: &'a ConfigEos,
    /// The installation's measurement sequence.
    pub measurement: &'a mut Measurement,
    /// EMS start, if set.
    pub start: Option<&'a DateTime>,
    /// Reused file cache and request context state.
    pub cache: &'a Registry,
    /// Outgoing HTTP or an offline fixture.
    pub transport: &'a dyn Transport,
    /// Retry delays in seconds, injectable for tests.
    pub wait: &'a dyn Fn(u64),
}

impl<'a> Inputs<'a> {
    /// Borrow the caller's services. No provider is constructed or updated here.
    pub fn new(
        config: &'a ConfigEos,
        measurement: &'a mut Measurement,
        start: Option<&'a DateTime>,
        cache: &'a Registry,
        transport: &'a dyn Transport,
    ) -> Self {
        Self {
            config,
            measurement,
            start,
            cache,
            transport,
            wait: &|s| std::thread::sleep(std::time::Duration::from_secs(s)),
        }
    }
}

/// A provider's `_update_data` call, after selection and retention.
pub struct Update<'a, 'b> {
    /// Provider identifier.
    pub id: &'a str,
    /// Current records and last refresh time. Providers set the time on a fetch.
    pub base: &'a mut ProviderBase,
    /// Current services and settings.
    pub inputs: &'a mut Inputs<'b>,
    /// Bounds with this provider's minimum history.
    pub window: Window,
    /// Bypass the request cache.
    pub force_update: bool,
    /// Latest original price, before extrapolation.
    pub highest_orig_datetime: &'a mut Option<DateTime>,
    /// The rest of the registry, with writes from earlier providers already visible.
    pub others: &'a mut Prediction,
}

type Updater = Box<dyn FnMut(&mut Update<'_, '_>) -> Result<()>>;
struct Handler {
    highest: Option<DateTime>,
    update: Option<Updater>,
}

fn price_series(id: &str) -> bool {
    id.starts_with("ElecPrice") || id.starts_with("FeedInTariff")
}

fn archive_prices(config: &ConfigEos) -> bool {
    matches!(
        config
            .section("prediction")
            .and_then(|p| attr(p, "keep_price_history")),
        Some(Value::Bool(true))
    )
}

/// Ordered, caller-owned prediction registry. The data container needs only
/// configuration for reads. The update view additionally borrows the run's services.
pub struct Prediction {
    data: DataContainer<ConfigEos>,
    failures: BTreeMap<&'static str, &'static str>,
    handlers: BTreeMap<&'static str, Handler>,
}

impl Prediction {
    /// Build all providers, including disabled ones, without persistent storage.
    pub fn new(config: &ConfigEos) -> Result<Self> {
        Self::with_stores(config, |_| Ok(None))
    }

    /// Attach an optional store to each provider namespace before its first read.
    pub fn with_stores(
        config: &ConfigEos,
        mut store: impl FnMut(&str) -> Result<Option<Box<dyn RecordStore>>>,
    ) -> Result<Self> {
        let mut data = DataContainer::<ConfigEos>::new(Vec::new());
        let mut handlers = BTreeMap::new();
        for &(section, ids) in GROUPS {
            for &id in ids {
                let mut provider = Provider::new(
                    id,
                    registry::class(config, section, id)?,
                    move |config| selected(config, section) == Some(id),
                    |_, _, _| Err(DataError::runtime("Prediction updates require EMS inputs")),
                );
                if let Some(store) = store(id)? {
                    let sequence =
                        DataSequence::new(provider.sequence().record_class().clone(), id)
                            .with_store(store);
                    provider = provider.with_sequence(sequence);
                }
                data.providers.push(Box::new(provider));
                handlers.insert(
                    id,
                    Handler {
                        highest: None,
                        update: None,
                    },
                );
            }
        }
        let mut prediction = Self {
            data,
            handlers,
            failures: BTreeMap::new(),
        };
        crate::fixed::register(&mut prediction)?;
        crate::import::register(&mut prediction)?;
        prediction.configure(config)?;
        Ok(prediction)
    }

    /// Refresh dynamic presence keys and sequence settings after a configuration change.
    pub fn configure(&mut self, config: &ConfigEos) -> Result<()> {
        let zone = config
            .get_nested_value("general/timezone")
            .map_err(DataError::from_model)?;
        let settings = SequenceSettings {
            timezone: zone.as_str_like().map(str::to_owned),
            keep_duration_h: integer(config, "database", "keep_duration_h")?,
            autosave_interval_sec: integer(config, "database", "autosave_interval_sec")?,
        };
        self.apply_settings(config, &settings);
        Ok(())
    }

    /// Apply the installation's already validated sequence settings to all providers.
    pub fn apply_settings(&mut self, config: &ConfigEos, settings: &SequenceSettings) {
        let archive = archive_prices(config);
        for p in &mut self.data.providers {
            if p.provider_id() == "PresenceHistory" {
                p.sequence_mut()
                    .set_record_class(registry::presence_class(config));
            }
            p.sequence_mut().settings = settings.clone();
            if price_series(p.provider_id()) {
                // Aggregating quarter-hour prices to hours loses both training
                // samples and price spikes even inside the default fit window.
                let sequence = p.sequence_mut();
                sequence.compact_tiers.clear();
                if archive && sequence.db_enabled() {
                    sequence.settings.keep_duration_h = None;
                }
            }
        }
    }

    /// Attach an updater, optionally closing over long-lived provider state.
    pub fn set_updater(
        &mut self,
        id: &str,
        update: impl FnMut(&mut Update<'_, '_>) -> Result<()> + 'static,
    ) -> Result<()> {
        self.handlers
            .get_mut(id)
            .ok_or_else(|| DataError::value(format!("Unknown provider id: '{id}'.")))?
            .update = Some(Box::new(update));
        Ok(())
    }

    /// Check the full installation after registering all provider families.
    ///
    /// # Errors
    /// The first provider without an update function.
    pub fn check_registration(&self) -> Result<()> {
        let expected = GROUPS.iter().flat_map(|(_, ids)| ids.iter().copied());
        if !self.provider_ids().into_iter().eq(expected.clone()) {
            return Err(DataError::runtime("Incomplete prediction registry"));
        }
        for id in expected {
            let handler = self
                .handlers
                .get(id)
                .ok_or_else(|| DataError::runtime("Missing prediction handler"))?;
            if handler.update.is_none() {
                return Err(DataError::not_implemented(format!(
                    "No updater registered for {id}"
                )));
            }
        }
        Ok(())
    }

    /// Enabled sources with safe error categories and provider-reported data timestamps.
    pub fn observations<'a>(
        &'a self,
        config: &'a ConfigEos,
    ) -> impl Iterator<Item = (&'a str, Option<&'a DateTime>, Option<&'static str>)> {
        self.data
            .providers
            .iter()
            .filter(|p| p.enabled(config))
            .map(|p| {
                let id = p.provider_id();
                (
                    id,
                    p.base().update_datetime.as_ref(),
                    self.failures.get(id).copied(),
                )
            })
    }

    /// Every provider in update order.
    pub fn provider_ids(&self) -> Vec<&str> {
        self.data
            .providers
            .iter()
            .map(|p| p.provider_id())
            .collect()
    }
    /// Current selection in update order.
    pub fn enabled_provider_ids<'a>(&'a self, config: &ConfigEos) -> Vec<&'a str> {
        self.data
            .providers
            .iter()
            .filter(|p| p.enabled(config))
            .map(|p| p.provider_id())
            .collect()
    }
    /// Provider records and refresh timestamp, including disabled providers.
    pub fn provider_by_id(&mut self, id: &str) -> Result<&mut ProviderBase> {
        Ok(self.data.provider_by_id(id)?.base_mut())
    }
    /// Most recent original price or tariff, before any forecast extension.
    pub fn highest_orig_datetime(&self, id: &str) -> Option<&DateTime> {
        self.handlers.get(id)?.highest.as_ref()
    }
    /// Active records for a configuration section such as elecfee or weather.
    pub fn selected_sequence(
        &mut self,
        config: &ConfigEos,
        section: &str,
    ) -> Option<&mut DataSequence> {
        let id = selected(config, section)?;
        self.data
            .providers
            .iter_mut()
            .find(|p| p.provider_id() == id)
            .map(|p| p.sequence_mut())
    }

    /// `PredictionProvider.update_data` for one provider, reporting its error directly.
    pub fn update_provider(
        &mut self,
        id: &str,
        inputs: &mut Inputs<'_>,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.configure(inputs.config)?;
        self.run(id, inputs, force_enable, force_update)
    }

    fn run(
        &mut self,
        id: &str,
        inputs: &mut Inputs<'_>,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        let Some(index) = self
            .data
            .providers
            .iter()
            .position(|p| p.provider_id() == id)
        else {
            return self.data.provider_by_id(id).map(drop);
        };
        let Some((id, mut handler)) = self.handlers.remove_entry(id) else {
            return Err(DataError::runtime("Missing prediction handler"));
        };
        // Lend the rest of the registry to the updater without a lock or record copies.
        // Restore the exact position and all partial writes even when a provider fails.
        let mut provider = self.data.providers.remove(index);
        let mut active = Active {
            id,
            provider: provider.as_mut(),
            handler: &mut handler,
            others: self,
        };
        // An unwinding updater must also return its slot. Resume the panic so
        // the worker still fails the operation and its receipt.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            active.update_data(inputs, force_enable, force_update)
        }));
        self.data.providers.insert(index, provider);
        self.handlers.insert(id, handler);
        let result = match outcome {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        };
        if let Err(e) = &result {
            let reason = match e.class.as_str() {
                "Timeout" | "ReadTimeout" | "ConnectTimeout" => "timeout",
                "ConnectionError" | "SSLError" | "RequestException" => "connection",
                "HTTPError" => "http",
                "NotSupported" | "MemoryError" => "limit",
                "ValueError" | "JSONDecodeError" | "ValidationError" => "invalid",
                _ => "update",
            };
            self.failures.insert(id, reason);
        } else if force_enable || self.data.providers[index].enabled(inputs.config) {
            self.failures.remove(id);
        }
        result
    }

    /// Visit every provider, collecting failures of enabled providers after the pass.
    pub fn update_data(
        &mut self,
        inputs: &mut Inputs<'_>,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.update_reporting(inputs, force_enable, force_update, |_, _| {})
    }

    /// Report each failed provider and its enabled flag. A forced update of
    /// a disabled provider warrants a warning but does not fail the pass.
    ///
    /// # Errors
    /// Returns configuration errors or the combined errors of enabled providers.
    pub fn update_reporting(
        &mut self,
        inputs: &mut Inputs<'_>,
        force_enable: bool,
        force_update: bool,
        mut failure: impl FnMut(&'static str, bool),
    ) -> Result<()> {
        self.configure(inputs.config)?;
        let mut errors = Vec::new();
        let flag = |b| if b { "True" } else { "False" };
        for &(section, ids) in GROUPS {
            for &id in ids {
                if let Err(e) = self.run(id, inputs, force_enable, force_update) {
                    let enabled = selected(inputs.config, section) == Some(id);
                    failure(id, enabled);
                    if !enabled {
                        continue;
                    }
                    errors.push(format!(
                        "Provider {id} fails on update - enabled=True, force_enable={}, force_update={}:\n{}",
                        flag(force_enable), flag(force_update), e.py_str()
                    ));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(DataError::runtime(errors.join("\n")))
        }
    }

    /// Keys of the enabled records, including computed fields.
    pub fn record_keys(&self, c: &ConfigEos) -> Vec<String> {
        self.data.record_keys(c)
    }
    /// Writable keys of enabled records.
    pub fn record_keys_writable(&self, c: &ConfigEos) -> Vec<String> {
        self.data.record_keys_writable(c)
    }
    /// Original samples on their native grid.
    pub fn key_to_raw_series(
        &mut self,
        c: &ConfigEos,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
    ) -> Result<Series> {
        // PVForecastProvider.key_to_raw_series: records that only hold a measured value are
        // no forecast slots.
        if !dropna
            && matches!(key, eos_pvfeed::AC | eos_pvfeed::DC)
            && let Some(p) =
                self.data.providers.iter_mut().find(|p| {
                    p.enabled(c) && p.sequence().record_class().has_key(akkudoktor::MEASURED)
                })
        {
            return forecast_slots(p.sequence_mut(), key, start, end);
        }
        self.data.key_to_raw_series(c, key, start, end, dropna)
    }
    /// Resample a key from the first matching enabled provider.
    pub fn key_to_series(
        &mut self,
        c: &ConfigEos,
        key: &str,
        query: &SeriesQuery,
    ) -> Result<Series> {
        self.data.key_to_series(c, key, query)
    }
    /// Resampled values only.
    pub fn key_to_array(
        &mut self,
        c: &ConfigEos,
        key: &str,
        query: &SeriesQuery,
    ) -> Result<Column> {
        self.data.key_to_array(c, key, query)
    }
    /// Aligned data for multiple keys.
    pub fn keys_to_dataframe(
        &mut self,
        c: &ConfigEos,
        keys: &[String],
        query: &SeriesQuery,
    ) -> Result<Frame> {
        self.data.keys_to_dataframe(c, keys, query)
    }
    /// Delete a key over an exclusive-end range.
    pub fn key_delete_by_datetime(
        &mut self,
        c: &ConfigEos,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
    ) -> Result<()> {
        let mut edits = Vec::new();
        for provider in self.data.providers.iter_mut().filter(|p| p.enabled(c)) {
            match provider.sequence_mut().prepare_delete(key, start, end) {
                Ok(edit) => edits.push(edit),
                Err(e) if e.is_key_error() => {}
                Err(e) => return Err(e),
            }
        }
        if edits.is_empty() {
            return Err(DataError::key(format!("key `{key}` is not in predictions")));
        }
        for edit in edits {
            edit();
        }
        Ok(())
    }
    /// Unsaved edits in providers backed by a database.
    pub fn pending_writes(&self) -> usize {
        self.data
            .providers
            .iter()
            .map(|p| p.sequence())
            .filter(|s| s.db_enabled())
            .map(DataSequence::pending_writes)
            .sum()
    }
    /// Save all providers.
    pub fn save(&mut self) -> Result<bool> {
        self.data.save()
    }
    /// Load all providers.
    pub fn load(&mut self) -> Result<bool> {
        self.data.load()
    }
    /// Vacuum all provider stores.
    pub fn db_vacuum(&mut self) -> Result<()> {
        self.data.db_vacuum()
    }
    /// Compact all provider stores.
    pub fn db_compact(&mut self) -> Result<()> {
        self.data.db_compact()
    }
    /// Statistics by provider namespace.
    pub fn db_get_stats(&mut self) -> Result<Value> {
        self.data.db_get_stats()
    }
}

struct Active<'a> {
    id: &'static str,
    provider: &'a mut dyn DataProvider<ConfigEos>,
    handler: &'a mut Handler,
    others: &'a mut Prediction,
}

impl DataProvider<Inputs<'_>> for Active<'_> {
    fn provider_id(&self) -> &str {
        self.id
    }
    fn enabled(&self, inputs: &Inputs<'_>) -> bool {
        self.provider.enabled(inputs.config)
    }
    fn base(&self) -> &ProviderBase {
        self.provider.base()
    }
    fn base_mut(&mut self) -> &mut ProviderBase {
        self.provider.base_mut()
    }
    fn update_records(&mut self, inputs: &mut Inputs<'_>, force_update: bool) -> Result<()> {
        let mut minimum = historic_hours_min(self.id);
        if registry::uses_price_history(self.id) {
            let days = integer(inputs.config, "prediction", "price_lookback_days")?.unwrap_or(35);
            minimum = minimum.max(days * 24);
        }
        let window = Window::new(inputs.config, inputs.start, minimum)?;
        let archive = price_series(self.id)
            && self.base().sequence.db_enabled()
            && archive_prices(inputs.config);
        if !archive && (window.keep_datetime.is_some() || !price_series(self.id)) {
            self.sequence_mut()
                .delete_by_datetime(None, window.keep_datetime.as_ref())?;
        }
        let update = self.handler.update.as_mut().ok_or_else(|| {
            DataError::not_implemented(format!("No updater registered for {}", self.id))
        })?;
        update(&mut Update {
            id: self.id,
            base: self.provider.base_mut(),
            inputs,
            window,
            force_update,
            highest_orig_datetime: &mut self.handler.highest,
            others: self.others,
        })
    }
}
