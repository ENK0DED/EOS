//! Ordered provider dispatch and bulk operations of core/dataabc.py:DataContainer.

use eos_pydantic::value::{Dict, Value};
use eos_time::datetime::{DateTime, Units};
use eos_time::timedelta::Num;
use std::collections::BTreeSet;

use crate::import::{Frame, FrameColumn};
use crate::provider::DataProvider;
use crate::sequence::{DataSequence, SeriesQuery, py_list};
use crate::series::{Column, Series};
use crate::timestamp::{instant_us, to_local};
use crate::{DataError, Result};

/// The module of the reference that logs here.
const MODULE: &str = "core.dataabc";

/// Log a failed `update_data` of a provider: an error if the provider is enabled, else a
/// warning. Returns the text for the exception of the container. The reference adds the
/// traceback to both.
pub fn update_failure(
    id: &str,
    enabled: bool,
    force_enable: bool,
    force_update: bool,
    error: &DataError,
) -> String {
    let flag = |b| if b { "True" } else { "False" };
    let text = |reason: String| {
        format!(
            "Provider {id} fails on update - enabled={}, force_enable={}, force_update={}:\n{reason}",
            flag(enabled),
            flag(force_enable),
            flag(force_update)
        )
    };
    if enabled {
        eos_log::error!(MODULE, "{}", text(error.log_str()));
    } else {
        eos_log::warning!(MODULE, "{}", text(error.log_str()));
    }
    text(error.py_str())
}

/// `logger.error(error)` and `raise RuntimeError(error)` for an operation on one provider.
fn operation_failure(id: &str, op: &str, error: &DataError) -> DataError {
    let text = format!("Provider {id} fails on {op}: {}", error.py_str());
    eos_log::error!(MODULE, "{text}");
    DataError::runtime(text)
}

/// DataContainer. Mutable access serializes bulk operations like the Python lock.
pub struct DataContainer<C: ?Sized> {
    /// Providers in dispatch order, including disabled ones.
    pub providers: Vec<Box<dyn DataProvider<C>>>,
}

impl<C: ?Sized> DataContainer<C> {
    /// Construct a container from its providers.
    #[must_use]
    pub fn new(providers: Vec<Box<dyn DataProvider<C>>>) -> Self {
        Self { providers }
    }

    /// DataContainer.enabled_providers, in configuration order.
    pub fn enabled_providers<'a>(
        &'a self,
        inputs: &'a C,
    ) -> impl Iterator<Item = &'a dyn DataProvider<C>> {
        self.providers
            .iter()
            .filter(move |p| p.enabled(inputs))
            .map(Box::as_ref)
    }

    /// DataContainer.record_keys, in deterministic set order.
    pub fn record_keys(&self, inputs: &C) -> Vec<String> {
        self.enabled_providers(inputs)
            .flat_map(|p| p.sequence().record_keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// DataContainer.record_keys_writable.
    pub fn record_keys_writable(&self, inputs: &C) -> Vec<String> {
        self.enabled_providers(inputs)
            .flat_map(|p| p.sequence().record_keys_writable())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// DataContainer.provider_by_id includes disabled providers. Last duplicate wins.
    ///
    /// # Errors
    /// ValueError for an unknown provider.
    pub fn provider_by_id(&mut self, id: &str) -> Result<&mut (dyn DataProvider<C> + 'static)> {
        let mut ids = Vec::new();
        for p in &self.providers {
            let name = p.provider_id().to_owned();
            if !ids.contains(&name) {
                ids.push(name);
            }
        }
        self.providers
            .iter_mut()
            .rev()
            .find(|p| p.provider_id() == id)
            .map(Box::as_mut)
            .ok_or_else(|| {
                let text = format!(
                    "Unknown provider id: '{id}' of 'dict_keys({})'.",
                    py_list(&ids)
                );
                eos_log::error!(MODULE, "{text}");
                DataError::value(text)
            })
    }

    /// DataContainer.update_data tries every provider, including after failures.
    ///
    /// # Errors
    /// RuntimeError collecting enabled providers' failures without Python tracebacks.
    pub fn update_data(
        &mut self,
        inputs: &mut C,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        let mut errors = Vec::new();
        for provider in &mut self.providers {
            if let Err(e) = provider.update_data(inputs, force_enable, force_update) {
                let enabled = provider.enabled(inputs);
                let id = provider.provider_id();
                let text = update_failure(id, enabled, force_enable, force_update, &e);
                if enabled {
                    errors.push(text);
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(DataError::runtime(errors.join("\n")))
        }
    }

    fn first<T>(
        &mut self,
        inputs: &C,
        key: &str,
        list_ids: bool,
        read: impl Fn(&mut DataSequence) -> Result<T>,
    ) -> Result<T> {
        let mut ids = Vec::new();
        for p in self.providers.iter_mut().filter(|p| p.enabled(inputs)) {
            match read(p.sequence_mut()) {
                Err(e) if e.is_key_error() => ids.push(p.provider_id().to_owned()),
                other => return other,
            }
        }
        let suffix = if list_ids {
            format!(" in enabled providers '{}'", py_list(&ids))
        } else {
            String::new()
        };
        Err(DataError::key(format!(
            "No data found for key '{key}'{suffix}."
        )))
    }

    /// DataContainer.key_to_raw_series.
    ///
    /// # Errors
    /// Missing key or sequence error.
    pub fn key_to_raw_series(
        &mut self,
        inputs: &C,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
    ) -> Result<Series> {
        self.first(inputs, key, false, |s| {
            s.key_to_raw_series(key, start, end, dropna)
        })
    }

    /// DataContainer.key_to_series.
    ///
    /// # Errors
    /// Missing key or sequence error.
    pub fn key_to_series(&mut self, inputs: &C, key: &str, query: &SeriesQuery) -> Result<Series> {
        self.first(inputs, key, true, |s| s.key_to_series(key, query))
    }

    /// DataContainer.key_to_array.
    ///
    /// # Errors
    /// Missing key or sequence error.
    pub fn key_to_array(&mut self, inputs: &C, key: &str, query: &SeriesQuery) -> Result<Column> {
        self.first(inputs, key, false, |s| s.key_to_array(key, query))
    }

    fn frame_query(&mut self, inputs: &C, query: &SeriesQuery) -> Result<SeriesQuery> {
        let mut q = query.clone();
        q.start = q.start.as_ref().map(to_local).transpose()?;
        q.end = q.end.as_ref().map(to_local).transpose()?;
        for p in self.providers.iter_mut().filter(|p| p.enabled(inputs)) {
            if query.start.is_none()
                && let Some(dt) = p.sequence_mut().min_datetime()?
                && Some(instant_us(&dt)?)
                    < q.start
                        .as_ref()
                        .map(instant_us)
                        .transpose()?
                        .or(Some(i64::MAX))
            {
                q.start = Some(dt);
            }
            if query.end.is_none()
                && let Some(dt) = p.sequence_mut().max_datetime()?
                && Some(instant_us(&dt)?) > q.end.as_ref().map(instant_us).transpose()?
            {
                q.end = Some(dt);
            }
        }
        if query.end.is_none()
            && let Some(dt) = &q.end
        {
            q.end = Some(dt.add(&Units {
                seconds: Num::Int(1),
                ..Default::default()
            })?);
        }
        if q.start.is_none() || q.end.is_none() {
            let show = |d: &Option<DateTime>| {
                d.as_ref()
                    .map(DateTime::str)
                    .transpose()
                    .map(|s| s.unwrap_or_else(|| "None".into()))
            };
            return Err(DataError::value(format!(
                "Can not determine datetime range. Got '{}'..'{}'.",
                show(&q.start)?,
                show(&q.end)?
            )));
        }
        Ok(q)
    }

    /// DataContainer.keys_to_dataframe. Infer missing bounds across all enabled providers.
    ///
    /// # Errors
    /// Missing range, empty selection, mismatched grids or sequence error.
    pub fn keys_to_dataframe(
        &mut self,
        inputs: &C,
        keys: &[String],
        query: &SeriesQuery,
    ) -> Result<Frame> {
        if keys.is_empty() {
            return Err(DataError::value("keys must not be empty."));
        }
        let q = self.frame_query(inputs, query)?;
        let mut index = None;
        let mut columns = Vec::new();
        let mut seen = BTreeSet::new();
        let mut text = 0usize;
        for key in keys {
            if !seen.insert(key) {
                continue;
            }
            let series = self.key_to_series(inputs, key, &q).map_err(|e| {
                if e.is_key_error() {
                    DataError::key(format!(
                        "Failed to retrieve data for key '{key}': {}",
                        e.py_str()
                    ))
                } else {
                    e
                }
            })?;
            if columns.len().saturating_add(1).saturating_mul(series.len()) > 10_000_000 {
                return Err(DataError::not_supported("frame exceeds ten million cells"));
            }
            text = text.saturating_add(series.values.text_bytes());
            crate::resample::check_text_bytes(text)?;
            if let Some(reference) = &index {
                if reference != &series.index {
                    // The reference adds the text of both pandas indexes.
                    eos_log::error!(
                        MODULE,
                        "keys_to_dataframe: Time index mismatch for key '{key}'."
                    );
                    return Err(DataError::value(format!(
                        "Time index mismatch for key '{key}'."
                    )));
                }
            } else {
                index = Some(series.index);
            }
            columns.push(FrameColumn {
                name: key.clone(),
                values: series.values,
                datetime: false,
            });
        }
        Ok(Frame {
            index: Some(
                index
                    .unwrap_or_default()
                    .into_iter()
                    .map(crate::timestamp::datetime_utc)
                    .collect::<Result<_>>()?,
            ),
            columns,
        })
    }

    /// DataContainer.key_delete_by_datetime visits all enabled providers.
    ///
    /// # Errors
    /// `KeyError` if no enabled provider has the key; another error of a provider.
    pub fn key_delete_by_datetime(
        &mut self,
        inputs: &C,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
    ) -> Result<()> {
        let mut missing = true;
        for p in self.providers.iter_mut().filter(|p| p.enabled(inputs)) {
            match p.sequence_mut().key_delete_by_datetime(key, start, end) {
                Ok(()) => missing = false,
                Err(e) if e.is_key_error() => {}
                Err(e) => return Err(e),
            }
        }
        if missing {
            Err(DataError::key(format!("key `{key}` is not in predictions")))
        } else {
            Ok(())
        }
    }

    fn bulk(
        &mut self,
        op: &str,
        mut run: impl FnMut(&mut DataSequence) -> Result<bool>,
    ) -> Result<bool> {
        let mut all = true;
        for p in &mut self.providers {
            all &= run(p.sequence_mut()).map_err(|e| operation_failure(p.provider_id(), op, &e))?;
        }
        Ok(all)
    }

    /// DataContainer.save.
    ///
    /// # Errors
    /// RuntimeError on the first store failure.
    pub fn save(&mut self) -> Result<bool> {
        self.bulk("save", DataSequence::save)
    }
    /// DataContainer.load.
    ///
    /// # Errors
    /// RuntimeError on the first store failure.
    pub fn load(&mut self) -> Result<bool> {
        self.bulk("load", DataSequence::load)
    }
    /// DataContainer.db_vacuum.
    ///
    /// # Errors
    /// RuntimeError on the first store failure.
    pub fn db_vacuum(&mut self) -> Result<()> {
        self.bulk("db vacuum", |s| s.db_vacuum(None, None).map(|_| true))
            .map(drop)
    }
    /// DataContainer.db_compact.
    ///
    /// # Errors
    /// RuntimeError on the first store failure.
    pub fn db_compact(&mut self) -> Result<()> {
        self.bulk("db_compact", |s| s.db_compact(None).map(|_| true))
            .map(drop)
    }
    /// DataContainer.db_get_stats.
    ///
    /// # Errors
    /// RuntimeError on the first store failure.
    pub fn db_get_stats(&mut self) -> Result<Value> {
        let mut stats = Dict::new();
        for p in &mut self.providers {
            let result = p
                .sequence_mut()
                .db_get_stats()
                .map_err(|e| operation_failure(p.provider_id(), "db vacuum", &e))?;
            stats.insert(Value::from(p.db_namespace()), result);
        }
        Ok(Value::Dict(stats))
    }
}
