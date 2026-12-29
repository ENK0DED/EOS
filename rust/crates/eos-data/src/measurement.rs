//! measurement/measurement.py: raw samples, meter history, energy and persistence.

use crate::quality::{
    MeasurementSample, SampleQuality, measurement_sample, qualities, quality, sample_error,
    sample_quality,
};
use crate::record::{CONFIGURED_DATA, DATE_TIME, DataRecord, RecordClass};
use crate::sequence::{Changes, DataSequence, SequenceSettings, py_list};
use crate::settings::{Settings, field};
use crate::timestamp::{
    Bound, DbTimestamp, datetime_utc, duration_us, instant_us, now, parse_datetime, to_local,
};
use crate::{DataError, Result};
use eos_core::pathlib::{Fs, PyPath};
use eos_database::database::DatabaseEnv;
use eos_log::Level;
use eos_measurement::energy::{
    self, EnergyInterval, IntegrationMethod, MeasurementChannelSettings, Quantity,
    TimestampReference, Unit,
};
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, Int, Value};
use eos_time::datetime::{DateTime, Units};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::duration::Duration;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The module of the reference that logs here.
const MODULE: &str = "measurement.measurement";

/// MeasurementDataRecord, with quality hidden from numeric import and retrieval.
#[must_use]
pub fn measurement_record(keys: Vec<String>) -> RecordClass {
    RecordClass::new(
        "MeasurementDataRecord",
        Some(keys),
        &["sample_quality"],
        |b| {
            b.module("akkudoktoreos.measurement.measurement").field(
                "sample_quality",
                Type::Dict(
                    Box::new(Type::Str),
                    Box::new(Type::Model(Arc::clone(sample_quality()))),
                ),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
        },
    )
}

/// MeterPeriod: intersection of the meters' valid reading periods.
#[derive(Debug)]
pub struct MeterPeriod {
    /// Latest first reading.
    pub first: DateTime,
    /// Earliest last reading.
    pub last: DateTime,
    /// Meter limiting the end of the period.
    pub last_key: String,
}

/// The changes since the last save, for a save on another thread while the measurements are
/// in use, see [`Measurement::unsaved`].
pub struct Unsaved {
    changes: Changes,
    target: Target,
}

enum Target {
    Database(DatabaseEnv, String),
    File {
        fs: Fs,
        path: PyPath,
        keys: Dict,
        /// Those of all records.
        timestamps: Vec<DbTimestamp>,
    },
}

impl Unsaved {
    /// Adds the changes to the saved measurements. It can be repeated.
    ///
    /// # Errors
    ///
    /// Those of [`Measurement::save`], and a file without the other records.
    pub fn write(&self) -> Result<()> {
        let Changes {
            records, deleted, ..
        } = &self.changes;
        match &self.target {
            Target::Database(env, namespace) => {
                crate::database::write_separately(env.clone(), namespace, records.clone(), deleted)
            }
            Target::File {
                fs,
                path,
                keys,
                timestamps,
            } => {
                let mut rows = saved_records(fs, path)?;
                rows.extend(records.iter().cloned());
                let records = timestamps
                    .iter()
                    .map(|ts| rows.remove(ts))
                    .collect::<Option<_>>()
                    .ok_or_else(|| DataError::runtime("The measurement file is not complete"))?;
                replace_file(&fs.os_path(path), &file_text(records, keys.clone())?)
            }
        }
    }
}

/// The records of a measurement file, none without the file.
fn saved_records(fs: &Fs, path: &PyPath) -> Result<BTreeMap<DbTimestamp, Value>> {
    if !fs.exists(path)? {
        return Ok(BTreeMap::new());
    }
    let text = crate::import::read_data_file(fs, path)?;
    let file = eos_coremodel::pyjson::loads(&text).map_err(DataError::from_core)?;
    let Value::Dict(mut file) = file else {
        return Err(DataError::value("Expected measurement object"));
    };
    let Some(Value::List(records)) = file.remove(&Value::from("records")) else {
        return Ok(BTreeMap::new());
    };
    records
        .into_iter()
        .map(|record| {
            let date = match &record {
                Value::Dict(fields) => fields.get_str(DATE_TIME).and_then(Value::as_str_like),
                _ => None,
            }
            .ok_or_else(|| DataError::value("Expected measurement records"))?;
            let ts = DbTimestamp::from_datetime(&parse_datetime(date)?)?;
            Ok((ts, record))
        })
        .collect()
}

fn file_text(records: Vec<Value>, keys: Dict) -> Result<String> {
    use eos_coremodel::pyjson::{self, DumpsOptions, Indent, JsonDefault};
    let options = DumpsOptions {
        indent: Some(Indent::Width(4)),
        default: JsonDefault::Str,
        ..Default::default()
    };
    let mut data = Dict::from_str_pairs(vec![("records".into(), Value::List(records))]);
    for (name, value) in keys.iter() {
        data.insert(name.clone(), value.clone());
    }
    let json = pyjson::dumps(&Value::Dict(data), &options).map_err(DataError::from_core)?;
    if json.len() > crate::import::FILE_LIMIT as usize {
        return Err(DataError::value(
            "Measurement snapshot exceeds 128 MiB. Enable SQLite for larger histories.",
        ));
    }
    Ok(json)
}

fn replace_file(path: &Path, json: &str) -> Result<()> {
    eos_coremodel::persistence::replace(path, json.as_bytes())
        .inspect_err(|_| eos_log::error!(MODULE, "Cannot save measurements"))
        .map_err(|e| DataError::runtime(format!("Measurement snapshot failed: {}", e.kind())))
}

/// Measurement, owned by the caller. Imports and ordinary lookups use the sequence.
#[derive(Debug)]
pub struct Measurement {
    /// Measurement records and storage.
    pub sequence: DataSequence,
    pub(crate) settings: Settings,
    sensors: BTreeMap<String, MeasurementChannelSettings>,
}

/// `SENSOR_POWER_MAX_GAP_SECONDS`: the longest gap over which the reading of a heat source
/// power sensor without its own `channels` entry holds.
const SENSOR_POWER_MAX_GAP_SECONDS: i64 = 600;

/// `sensor_channel(quantity)`: the channel of a sensor without own `channels` entry. The
/// setting that names the sensor says what it measures: temperatures are in degC, presence
/// is 0 or 1, and powers are in W.
fn sensor_channel(quantity: Quantity) -> MeasurementChannelSettings {
    let power = quantity == Quantity::Power;
    MeasurementChannelSettings {
        quantity,
        unit: match quantity {
            Quantity::Power => Unit::W,
            Quantity::Presence => Unit::One,
            _ => Unit::DegC,
        },
        integration_method: power.then_some(IntegrationMethod::Hold),
        max_gap_seconds: power.then_some(Int::Small(SENSOR_POWER_MAX_GAP_SECONDS)),
        interval_seconds: None,
        timestamp_reference: None,
    }
}

fn merge_quality(seq: &mut DataSequence, dt: &DateTime, updates: &Dict) -> Result<()> {
    let pos = seq
        .position_at(dt)?
        .ok_or_else(|| DataError::runtime("Measurement sample was not stored."))?;
    seq.modify_at(pos, |class, r| {
        let mut merged = qualities(r).cloned().unwrap_or_default();
        for (k, v) in updates.iter() {
            merged.insert(k.clone(), v.clone());
        }
        class.set(r, "sample_quality", Value::Dict(merged))
    })
}

/// db_iterate_records uses whole UTC seconds even for a fractional bound.
pub(crate) fn window(
    seq: &mut DataSequence,
    lo: i64,
    hi: i64,
    visit: impl FnMut(&DataRecord) -> Result<()>,
) -> Result<()> {
    seq.visit_records(
        Bound::At(DbTimestamp::from_instant(lo)),
        Bound::At(DbTimestamp::from_instant(hi)),
        visit,
    )
}

fn valid(record: &DataRecord, key: &str, value: &Value) -> Result<bool> {
    Ok(energy::valid_reading(value, Some(&quality(record, key)?))?.is_some())
}

fn channels(row: &DataRecord) -> Option<(&DateTime, &Dict)> {
    let Value::Dict(data) = row.model()?.get(CONFIGURED_DATA)? else {
        return None;
    };
    Some((row.date_time()?, data))
}

fn distinct_keys(keys: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    keys.iter().filter(|k| seen.insert(*k)).cloned().collect()
}

// Project the sparse channel dictionary once per row. The key index keeps the
// caller's order even if channels arrive in a different order in each record.
fn meter_readings(
    seq: &mut DataSequence,
    keys: &[String],
    lo: i64,
    hi: i64,
    mut remaining: usize,
    mut visit: impl FnMut(usize, &DataRecord, &DateTime, &Value) -> Result<()>,
) -> Result<()> {
    let indices: BTreeMap<_, _> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    window(seq, lo, hi, |row| {
        let Some((dt, data)) = channels(row) else {
            return Ok(());
        };
        for (key, value) in data.iter() {
            if let Some(&i) = key.as_str_like().and_then(|k| indices.get(k)) {
                remaining = remaining.checked_sub(1).ok_or_else(|| {
                    DataError::not_supported("Too many meter readings in requested window")
                })?;
                visit(i, row, dt, value)?;
            }
        }
        Ok(())
    })
}

/// `name`, or `<name>-1`, `<name>-2`, ... if that exists: two files can be set aside within a
/// second.
fn free_name(name: &Path) -> PathBuf {
    let mut free = name.to_path_buf();
    let mut n = 0u32;
    while free.symlink_metadata().is_ok() {
        n += 1;
        let mut next = name.as_os_str().to_owned();
        next.push(format!("-{n}"));
        free = next.into();
    }
    free
}

/// `Measurement._measurement_file_path`.
fn measurement_file(folder: Option<&PyPath>) -> Option<PyPath> {
    if folder.is_none() {
        eos_log::error!(
            MODULE,
            "Path for measurements is missing. Please configure data folder path or database!"
        );
    }
    folder.map(|p| p.join("measurement.json"))
}

impl Measurement {
    /// Measurement with validated MeasurementCommonSettings and device measurement keys.
    ///
    /// # Errors
    /// Malformed settings instance.
    pub fn new(settings: &Value, device_keys: &[String]) -> Result<Self> {
        Self::with_settings(settings, device_keys, SequenceSettings::default())
    }

    fn record_class(settings: &Settings, device_keys: &[String]) -> RecordClass {
        // A sensor that also has a `channels` entry, or is used twice, is one key.
        let keys: Vec<_> = settings
            .channels
            .keys()
            .chain(device_keys)
            .cloned()
            .collect();
        measurement_record(distinct_keys(&keys))
    }

    /// Construct a measurement sequence using the installation's zone and retention.
    ///
    /// # Errors
    /// Malformed settings instance.
    pub fn with_settings(
        settings: &Value,
        device_keys: &[String],
        common: SequenceSettings,
    ) -> Result<Self> {
        let settings = Settings::from_instance(settings)?;
        let mut sequence =
            DataSequence::new(Self::record_class(&settings, device_keys), "Measurement");
        sequence.settings = common;
        sequence.compact_tiers.clear();
        sequence.text_is_no_value = true;
        Ok(Self {
            sequence,
            settings,
            sensors: BTreeMap::new(),
        })
    }

    /// Apply a new configuration without discarding history, pending saves or warnings.
    ///
    /// # Errors
    /// Malformed settings leave the current configuration unchanged.
    pub fn reconfigure(
        &mut self,
        settings: &Value,
        device_keys: &[String],
        common: SequenceSettings,
    ) -> Result<()> {
        Self::prepare_reconfigure(settings, device_keys)?(self, common);
        Ok(())
    }

    /// Validate channel settings before applying a configuration change.
    ///
    /// # Errors
    /// Malformed settings instance.
    pub fn prepare_reconfigure(
        settings: &Value,
        device_keys: &[String],
    ) -> Result<impl FnOnce(&mut Self, SequenceSettings) + use<>> {
        let settings = Settings::from_instance(settings)?;
        let class = Self::record_class(&settings, device_keys);
        Ok(move |measurement: &mut Self, common| {
            measurement.sequence.set_record_class(class);
            measurement.sequence.settings = common;
            measurement.settings = settings;
        })
    }

    /// What the sensors of the thermal zones and heat sources measure
    /// (`measurement_quantities`), zones first; the first entry of a key counts.
    /// Their keys must be among the device keys. Kept by [`Self::reconfigure`].
    pub fn set_sensors(&mut self, sensors: impl IntoIterator<Item = (String, Quantity)>) {
        self.sensors.clear();
        for (key, quantity) in sensors {
            self.sensors
                .entry(key)
                .or_insert_with(|| sensor_channel(quantity));
        }
    }

    /// Measurement.measurement_channel: a `channels` entry comes first, then a legacy
    /// cumulative kWh meter, then a sensor of a thermal zone or heat source.
    ///
    /// # Errors
    /// Unknown key or untyped device reading.
    pub fn measurement_channel(&self, key: &str) -> Result<&MeasurementChannelSettings> {
        self.settings
            .channels
            .get(key)
            .or_else(|| self.sensors.get(key))
            .ok_or_else(|| {
                DataError::value(format!(
                    "No measurement channel definition for {}.",
                    Value::from(key).repr()
                ))
            })
    }

    /// Measurement.latest_reading: the latest valid reading at or before `target`, at most
    /// `max_age` old. Readings that are not finite numbers or are marked invalid or
    /// unavailable are skipped, so an older valid one counts.
    ///
    /// # Errors
    /// `KeyError` for an unknown key; store or value conversion error.
    pub fn latest_reading(
        &mut self,
        key: &str,
        target: &DateTime,
        max_age: &Duration,
    ) -> Result<Option<f64>> {
        self.sequence.validate_key(key)?;
        let target = instant_us(target)?;
        let mut latest = None;
        self.sequence.visit_records(
            Bound::At(DbTimestamp::from_instant(target - duration_us(max_age))),
            Bound::At(DbTimestamp::from_instant(target).after()),
            |row| {
                if let Some(value) = row.configured_value(key)
                    && let Some(value) = energy::valid_reading(value, Some(&quality(row, key)?))?
                {
                    latest = Some(value);
                }
                Ok(())
            },
        )?;
        Ok(latest)
    }

    pub(crate) fn energy_channel(&self, key: &str) -> Result<&MeasurementChannelSettings> {
        let channel = self.measurement_channel(key)?;
        if matches!(channel.quantity, Quantity::Presence | Quantity::Temperature) {
            return Err(DataError::value(format!(
                "Measurement channel {} does not represent power or energy.",
                Value::from(key).repr()
            )));
        }
        Ok(channel)
    }

    /// Measurement.import_samples checks the entire batch before the first write.
    ///
    /// # Errors
    /// Invalid sample, channel, presence value or storage failure.
    pub fn import_samples(&mut self, samples: &[MeasurementSample]) -> Result<()> {
        let validated = samples
            .iter()
            .map(|s| s.to_instance().map_err(sample_error))
            .collect::<Result<Vec<_>>>()?;
        for s in samples {
            if self.measurement_channel(&s.key)?.quantity == Quantity::Presence
                && s.value.is_some_and(|x| x != 0.0 && x != 1.0)
            {
                return Err(DataError::value(
                    "Presence samples require 0, 1 or null; unknown is not absence.",
                ));
            }
        }
        for (s, v) in samples.iter().zip(validated) {
            let dt = to_local(&s.date_time)?;
            self.sequence.update_value(
                &dt,
                vec![(s.key.clone(), s.value.map_or(Value::None, Value::Float))],
            )?;
            merge_quality(
                &mut self.sequence,
                &dt,
                &Dict::from_str_pairs(vec![(s.key.clone(), field(&v, "quality").clone())]),
            )?;
        }
        Ok(())
    }

    /// Measurement.insert_by_datetime merges sample quality per channel.
    ///
    /// # Errors
    /// Record validation and store errors.
    pub fn insert_by_datetime(&mut self, record: DataRecord) -> Result<()> {
        let dt = record.date_time().cloned();
        let updates = qualities(&record).cloned();
        self.sequence.insert_by_datetime(record)?;
        if let (Some(dt), Some(updates)) = (dt, updates)
            && !updates.is_empty()
        {
            merge_quality(&mut self.sequence, &dt, &updates)?;
        }
        Ok(())
    }

    /// Measurement.get_samples. Pass 100000 for the default limit.
    ///
    /// # Errors
    /// Invalid bounds, sample or channel, or too many readings.
    pub fn get_samples(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
        max_samples: i64,
    ) -> Result<Vec<MeasurementSample>> {
        self.measurement_channel(key)?;
        if start.tz.is_none() || end.tz.is_none() {
            return Err(DataError::value("Explicit timezone required."));
        }
        let span = end.timestamp()? - start.timestamp()?;
        if span <= 0.0 || span > 90.0 * 86400.0 {
            return Err(DataError::value(
                "Require a positive range of at most 90 days.",
            ));
        }
        let limit = usize::try_from(max_samples)
            .ok()
            .filter(|n| (1..=250000).contains(n))
            .ok_or_else(|| {
                DataError::value("max_samples must be a positive integer at most 250000.")
            })?;
        let mut out = Vec::new();
        window(
            &mut self.sequence,
            instant_us(start)?,
            instant_us(end)?,
            |r| {
                if let (Some(v), Some(dt)) = (r.configured_value(key), r.date_time()) {
                    if out.len() >= limit {
                        return Err(DataError::value(format!(
                            "More than {limit} samples; request a shorter range."
                        )));
                    }
                    let mut fields = Dict::from_str_pairs(vec![
                        ("key".into(), Value::from(key)),
                        (
                            "date_time".into(),
                            eos_pydantic_time::objects::from_datetime(dt.clone()),
                        ),
                        ("value".into(), v.clone()),
                    ]);
                    if let Some(q) = qualities(r).and_then(|d| d.get_str(key)) {
                        fields.insert(Value::from("quality"), q.clone());
                    }
                    let sample = model_validate(measurement_sample(), &Value::Dict(fields), None)
                        .map_err(DataError::from_model)?;
                    out.push(MeasurementSample::from_instance(&sample).map_err(sample_error)?);
                }
                Ok(())
            },
        )?;
        Ok(out)
    }

    /// Measurement.keys_valid_datetimes, with invalid and unavailable readings removed.
    ///
    /// # Errors
    /// Store, time or value conversion error.
    pub fn keys_valid_datetimes(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
    ) -> Result<BTreeMap<String, Vec<DateTime>>> {
        let mut result: BTreeMap<_, _> = keys.iter().map(|k| (k.clone(), Vec::new())).collect();
        window(
            &mut self.sequence,
            instant_us(start)?,
            instant_us(end)?,
            |r| {
                for key in keys {
                    if let Some(value) = r.configured_value(key)
                        && let (Some(dt), Some(list)) = (r.date_time(), result.get_mut(key))
                        && valid(r, key, value)?
                    {
                        list.push(to_local(dt)?);
                    }
                }
                Ok(())
            },
        )?;
        Ok(result)
    }

    /// Valid UTC microsecond timestamps per distinct channel in [start, end),
    /// in order of first appearance in `keys`.
    /// The budget counts present readings, including invalid ones, before collection.
    ///
    /// # Errors
    /// Store, time or value conversion error, or more than `limit` readings.
    pub fn meter_instants(
        &mut self,
        keys: &[String],
        start: i64,
        end: i64,
        limit: usize,
    ) -> Result<Vec<Vec<i64>>> {
        let keys = distinct_keys(keys);
        let mut stamps = vec![Vec::new(); keys.len()];
        meter_readings(
            &mut self.sequence,
            &keys,
            start,
            end,
            limit,
            |i, row, dt, value| {
                if valid(row, &keys[i], value)? {
                    stamps[i].push(instant_us(dt)?);
                }
                Ok(())
            },
        )?;
        Ok(stamps)
    }

    fn edge(
        &mut self,
        keys: &[String],
        range: Range<Bound>,
        last: bool,
    ) -> Result<BTreeMap<String, DateTime>> {
        let mut wanted: BTreeSet<_> = keys.iter().map(String::as_str).collect();
        let zone = self
            .sequence
            .settings
            .timezone
            .clone()
            .map_or(TzArg::Local, TzArg::Name);
        let mut out = BTreeMap::new();
        if wanted.is_empty() {
            return Ok(out);
        }
        self.sequence
            .scan(range.start, range.end, last, |_, r, _| {
                let Some((dt, data)) = channels(r) else {
                    return Ok(true);
                };
                for (key, value) in data.iter() {
                    if let Some(key) = key.as_str_like()
                        && wanted.contains(key)
                        && valid(r, key, value)?
                    {
                        out.insert(key.to_owned(), dt.in_timezone(&zone)?);
                        wanted.remove(key);
                    }
                }
                Ok(!wanted.is_empty())
            })?;
        Ok(out)
    }

    /// Measurement.keys_first_datetime.
    ///
    /// # Errors
    /// Store, time or value conversion error.
    pub fn keys_first_datetime(&mut self, keys: &[String]) -> Result<BTreeMap<String, DateTime>> {
        self.edge(keys, Bound::Start..Bound::End, false)
    }
    /// Measurement.keys_last_datetime.
    ///
    /// # Errors
    /// Store, time or value conversion error.
    pub fn keys_last_datetime(&mut self, keys: &[String]) -> Result<BTreeMap<String, DateTime>> {
        self.edge(keys, Bound::Start..Bound::End, true)
    }

    /// Measurement.keys_common_period. Ties follow the caller's key order.
    ///
    /// # Errors
    /// Store, time or value conversion error.
    pub fn keys_common_period(
        &mut self,
        keys: &[String],
        consumer: &str,
    ) -> Result<Option<MeterPeriod>> {
        self.common_period(keys, consumer, Bound::Start..Bound::End)
    }

    /// Shared coverage in a model window (UTC microseconds), including the
    /// configured context for readings straddling either boundary.
    ///
    /// # Errors
    /// Store, time or value conversion error.
    pub fn meter_period_in(
        &mut self,
        keys: &[String],
        consumer: &str,
        range: Range<i64>,
    ) -> Result<Option<MeterPeriod>> {
        let context = self.settings.context * 1_000_000;
        let lo = DbTimestamp::from_instant(range.start.saturating_sub(context));
        let hi = DbTimestamp::from_instant(range.end.saturating_add(context));
        self.common_period(keys, consumer, Bound::At(lo)..Bound::At(hi))
    }

    fn common_period(
        &mut self,
        keys: &[String],
        consumer: &str,
        range: Range<Bound>,
    ) -> Result<Option<MeterPeriod>> {
        let Some(initial) = keys.first() else {
            return Ok(None);
        };
        let firsts = self.edge(keys, range.clone(), false)?;
        let topic = |key: &str| format!("meter-silent:{consumer}:{key}");
        for key in firsts.keys() {
            self.sequence.warnings.remove(&topic(key));
        }
        let mut silent = distinct_keys(keys);
        silent.retain(|key| !firsts.contains_key(key));
        if !silent.is_empty() {
            self.sequence.warn_once(
                Level::Warning,
                silent.iter().map(|key| topic(key)).collect(),
                format_args!(
                    "{consumer}: meter(s) {} have no valid readings (check the keys) - waiting \
                     for them.",
                    py_list(&silent)
                ),
            );
            return Ok(None);
        }
        let lasts = self.edge(keys, range, true)?;
        let (Some(mut first), Some(mut last)) = (firsts.get(initial), lasts.get(initial)) else {
            return Ok(None);
        };
        let (mut first_key, mut last_key) = (initial, initial);
        for key in keys {
            let (Some(a), Some(b)) = (firsts.get(key), lasts.get(key)) else {
                return Ok(None);
            };
            if instant_us(a)? > instant_us(first)? {
                first = a;
                first_key = key;
            }
            if instant_us(b)? < instant_us(last)? {
                last = b;
                last_key = key;
            }
        }
        let overlap = instant_us(first)? < instant_us(last)?;
        if !overlap && first_key != last_key {
            // Two meters that do not report together, e.g. a replaced meter.
            self.sequence.warn_once(
                Level::Warning,
                vec![format!("meter-no-period:{consumer}:{last_key}")],
                format_args!(
                    "{consumer}: meter '{last_key}' last reported at {}, before meter \
                     '{first_key}' started at {} - the meters share no period.",
                    last.str()?,
                    first.str()?
                ),
            );
            return Ok(None);
        }
        for key in keys {
            self.sequence
                .warnings
                .remove(&format!("meter-no-period:{consumer}:{key}"));
        }
        let topic = format!("meter-waiting:{consumer}");
        if !overlap {
            // One meter with a single reading so far.
            self.sequence.warn_once(
                Level::Info,
                vec![topic],
                format_args!(
                    "{consumer}: the meters {} have no period yet ({}) - waiting.",
                    py_list(&distinct_keys(keys)),
                    first.str()?
                ),
            );
            return Ok(None);
        }
        self.sequence.warnings.remove(&topic);
        Ok(Some(MeterPeriod {
            first: first.clone(),
            last: last.clone(),
            last_key: last_key.clone(),
        }))
    }

    /// Measurement.report_conversion_failure: log a failed meter energy conversion once per
    /// failure streak. True on the first failure of a streak.
    pub fn report_conversion_failure(&mut self, consumer: &str, message: &str) -> bool {
        self.sequence.warn_once(
            Level::Error,
            vec![format!("conversion-failed:{consumer}")],
            format_args!("{message}"),
        )
    }
    /// Measurement.clear_conversion_failure.
    pub fn clear_conversion_failure(&mut self, consumer: &str) {
        self.sequence
            .warnings
            .remove(&format!("conversion-failed:{consumer}"));
    }
    /// Measurement._reported_warnings: the conditions that are in the log and last.
    #[must_use]
    pub fn reported_warnings(&self) -> &BTreeSet<String> {
        &self.sequence.warnings
    }

    /// Measurement.db_keep_datetime uses the clock in eos-time's context. `None` if
    /// `measurement.historic_hours` sets no limit.
    ///
    /// # Errors
    /// Invalid historic hours or time overflow.
    pub fn db_keep_datetime(&self) -> Result<Option<DateTime>> {
        let Some(h) = &self.settings.historic_hours else {
            return Ok(None);
        };
        Ok(Some(now()?.subtract(&Units {
            hours: Num::Int(h.as_i64().ok_or_else(|| {
                DataError::new("OverflowError", "int too large to convert to float")
            })?),
            ..Default::default()
        })?))
    }

    /// Save pending database writes, or use measurement.json for a memory-only sequence.
    /// With a database nothing to write is no failure: a file beside it would become
    /// outdated and restore deleted measurements when the database is empty. The previous
    /// file stays intact until the new one is written. False without a data folder.
    ///
    /// # Errors
    /// Store, serialization and snapshot write failures are returned to the caller.
    pub fn save(&mut self, fs: &Fs, folder: Option<&PyPath>) -> Result<bool> {
        if self.sequence.db_enabled() {
            self.sequence.save()?;
            return Ok(true);
        }
        let Some(path) = measurement_file(folder) else {
            return Ok(false);
        };
        let json = self
            .file_text()
            .inspect_err(|_| eos_log::error!(MODULE, "Cannot save measurements"))?;
        replace_file(&fs.os_path(&path), &json)?;
        self.sequence.snapshot_saved();
        Ok(true)
    }

    /// Whether nothing was changed or deleted since the last save.
    pub fn is_saved(&self) -> bool {
        self.sequence.is_saved()
    }

    /// What [`Measurement::save`] would add to the saved measurements now. Tell a successful
    /// write with [`Measurement::saved`]. `None` if there is nothing or no place to save.
    /// `former` is an earlier result, whose changes are taken if none followed.
    ///
    /// # Errors
    ///
    /// Invalid records.
    pub fn unsaved(
        &mut self,
        fs: &Fs,
        folder: Option<&PyPath>,
        former: Option<Unsaved>,
    ) -> Result<Option<Unsaved>> {
        if self.is_saved() {
            return Ok(None);
        }
        let target = if self.sequence.db_enabled() {
            let namespace = self.sequence.db_namespace().to_owned();
            self.sequence
                .database()
                .map(|env| Target::Database(env, namespace))
        } else {
            measurement_file(folder).map(|path| Target::File {
                fs: fs.clone(),
                path,
                keys: self.file_keys(),
                timestamps: self.sequence.timestamps().to_vec(),
            })
        };
        let Some(target) = target else {
            return Ok(None);
        };
        let former = former.map(|former| former.changes);
        let changes = match former.filter(|changes| self.sequence.is_current(changes)) {
            Some(changes) => changes,
            None => self.sequence.changes()?,
        };
        Ok(Some(Unsaved { changes, target }))
    }

    /// Notes a successful write of `unsaved`.
    pub fn saved(&mut self, unsaved: &Unsaved) {
        self.sequence.changes_saved(&unsaved.changes);
    }

    fn file_keys(&self) -> Dict {
        let list = |keys: Vec<String>| Value::List(keys.into_iter().map(Value::Str).collect());
        Dict::from_str_pairs(vec![
            ("record_keys".into(), list(self.sequence.record_keys())),
            (
                "record_keys_writable".into(),
                list(self.sequence.record_keys_writable()),
            ),
        ])
    }

    fn file_text(&mut self) -> Result<String> {
        let Value::Dict(mut data) = self.sequence.to_dict()? else {
            return Err(DataError::runtime("Expected measurement object"));
        };
        let Some(Value::List(records)) = data.remove(&Value::from("records")) else {
            return Err(DataError::runtime("Expected measurement records"));
        };
        file_text(records, self.file_keys())
    }

    /// Warm the recent database window. Without a database, validate
    /// the entire measurement.json file before inserting any records. A file that cannot be
    /// read is kept under another name, as the next save replaces the file.
    ///
    /// # Errors
    /// Store or path lookup errors. Invalid files return false.
    pub fn load(&mut self, fs: &Fs, folder: Option<&PyPath>) -> Result<bool> {
        if self.sequence.db_enabled() {
            return self.sequence.load();
        }
        let Some(path) = measurement_file(folder) else {
            return Ok(false);
        };
        if !fs.exists(&path)? {
            return Ok(false);
        }
        let restored =
            crate::import::read_data_file(fs, &path).and_then(|text| self.restore_json(&text));
        if restored.is_err() {
            let format = Input::Str("YYYYMMDDTHHmmss".into());
            let utc = Input::Str("UTC".into());
            let stamp = to_datetime(&Input::None, &format, &utc, false, false)?;
            if let Formatted::Text(stamp) = stamp {
                let kept = path
                    .parent()
                    .join(format!("measurement.json.invalid-{stamp}"));
                let kept = free_name(&fs.os_path(&kept));
                eos_log::error!(
                    MODULE,
                    "Cannot load measurements, keeping the file as '{}'",
                    kept.display()
                );
                // The next save fails or replaces the file, as in the reference.
                if std::fs::rename(fs.os_path(&path), kept).is_err() {
                    eos_log::error!(MODULE, "Cannot rename '{}'", path.text());
                }
            }
            return Ok(false);
        }
        self.sequence.snapshot_saved();
        Ok(true)
    }

    /// File-validation part of Measurement.load.
    ///
    /// # Errors
    /// Invalid file, record or failed insertion.
    pub fn restore_json(&mut self, text: &str) -> Result<()> {
        let payload = eos_coremodel::pyjson::loads(text).map_err(DataError::from_core)?;
        let Value::Dict(d) = payload else {
            return Err(DataError::value("Expected measurement object"));
        };
        let Some(items) = d.get_str("records") else {
            return Ok(());
        };
        let Value::List(items) = items else {
            return Err(DataError::value("Expected measurement records"));
        };
        let records = items
            .iter()
            .map(|v| self.sequence.record_class().validate(v))
            .collect::<Result<Vec<_>>>()?;
        for record in records {
            self.insert_by_datetime(record)?;
        }
        Ok(())
    }
}

/// Channel window of Measurement._energy_converter, reused for balance intersections.
///
/// Interval energy readings whose source intervals overlap are found as the rows arrive.
/// Readings outside the configured context only serve this and give no energy.
pub(crate) struct History {
    channel: MeasurementChannelSettings,
    context: Range<DbTimestamp>,
    window: Range<f64>,
    last: Option<f64>,
    overlapping: Vec<f64>,
    // Overlapping readings whose source interval touches the window: how many, start of the
    // first interval and end of the last one.
    excluded: Option<(usize, Range<f64>)>,
    stamps: Vec<f64>,
    samples: Vec<(DateTime, Value)>,
    quality: Vec<(f64, SampleQuality)>,
}

impl History {
    /// The history of a channel for the window from `left` to `right`, in UTC microseconds.
    fn new(
        channel: MeasurementChannelSettings,
        context: Range<DbTimestamp>,
        (left, right): (i64, i64),
    ) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let seconds = |us: i64| us as f64 / 1e6;
        Self {
            channel,
            context,
            window: seconds(left)..seconds(right),
            last: None,
            overlapping: Vec::new(),
            excluded: None,
            stamps: Vec::new(),
            samples: Vec::new(),
            quality: Vec::new(),
        }
    }

    fn push(&mut self, key: &str, row: &DataRecord, dt: &DateTime, value: &Value) -> Result<()> {
        let stamp = dt.timestamp()?;
        if let Some(last) = self.last.replace(stamp) {
            for time in energy::overlapping_readings(&[last, stamp], &self.channel) {
                if self.overlapping.last() != Some(&time) {
                    self.overlapping.push(time);
                    self.exclude(time);
                }
            }
        }
        if !self.context.contains(&DbTimestamp::from_datetime(dt)?) {
            return Ok(());
        }
        self.stamps.push(stamp);
        self.samples.push((dt.clone(), value.clone()));
        self.quality.push((stamp, quality(row, key)?));
        Ok(())
    }

    /// Count an overlapping reading for [`Self::warn_overlapping`].
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    fn exclude(&mut self, time: f64) {
        let Some((duration, end)) = source_interval(&self.channel) else {
            return;
        };
        let duration = duration as f64;
        let from = if end { time - duration } else { time };
        let until = from + duration;
        if from >= self.window.end
            || until <= self.window.start
            || !self.context.contains(&DbTimestamp(time.floor() as i64))
        {
            return;
        }
        let (count, span) = self.excluded.get_or_insert((0, from..until));
        *count += 1;
        span.end = until;
    }

    /// `Measurement._warn_overlapping_readings`, after all readings of the window.
    #[allow(clippy::cast_possible_truncation)]
    fn warn_overlapping(&self, key: &str) -> Result<()> {
        let Some((count, span)) = &self.excluded else {
            return Ok(());
        };
        let date = |seconds: f64| -> Result<String> {
            Ok(datetime_utc((seconds * 1e6).round_ties_even() as i64)?.str()?)
        };
        eos_log::warning!(
            MODULE,
            "Overlapping source energy intervals for {}: {count} reading{} between {} and {} \
             excluded; the affected intervals are flagged 'overlapping_samples'.",
            Value::from(key).repr(),
            if *count == 1 { "" } else { "s" },
            date(span.start)?,
            date(span.end)?
        );
        Ok(())
    }

    /// The time (UTC microseconds) up to which readings after `stamp` change nothing: the
    /// source interval of a later reading that names its end starts up to its duration
    /// before it, if it overlaps.
    fn settled(&self, stamp: i64) -> i64 {
        match source_interval(&self.channel) {
            Some((duration, true)) => stamp.saturating_sub(duration.saturating_mul(1_000_000)),
            _ => stamp,
        }
    }

    // Keep the predecessor used by convert() for the next batch, even in a
    // long gap. Each channel advances independently of unrelated readings.
    fn trim_before(&mut self, start: &DateTime) -> Result<()> {
        let left = start.timestamp()?;
        let keep = self.stamps.partition_point(|t| *t < left).saturating_sub(1);
        self.stamps.drain(..keep);
        self.samples.drain(..keep);
        self.quality.drain(..keep);
        let first = self.stamps.first().copied().unwrap_or(left);
        let gone = self.overlapping.partition_point(|t| *t < first);
        self.overlapping.drain(..gone);
        Ok(())
    }

    pub fn convert(
        &self,
        start: &DateTime,
        end: &DateTime,
        seconds: i64,
    ) -> Result<Vec<EnergyInterval>> {
        let left = start.timestamp()?;
        let right = end.timestamp()?;
        let lo = self.stamps.partition_point(|t| *t < left).saturating_sub(1);
        let hi = (self.stamps.partition_point(|t| *t <= right) + 1).min(self.stamps.len());
        let data = self.samples.get(lo..hi).unwrap_or_default();
        let quality = self.quality.get(lo..hi).unwrap_or_default();
        let stamps = self.stamps.get(lo..hi).unwrap_or_default();
        let overlapping = match (stamps.first(), stamps.last()) {
            (Some(first), Some(last)) => {
                let from = self.overlapping.partition_point(|t| t < first);
                let to = self.overlapping.partition_point(|t| t <= last);
                self.overlapping.get(from..to).unwrap_or_default()
            }
            _ => &[],
        };
        Ok(energy::energy_intervals(
            data,
            &self.channel,
            start,
            end,
            &Int::Small(seconds),
            Some(quality),
            overlapping,
        )?)
    }
}

/// The duration in seconds of the source intervals of an interval energy channel, and
/// whether a reading names their end.
fn source_interval(channel: &MeasurementChannelSettings) -> Option<(i64, bool)> {
    let duration = channel.interval_seconds.as_ref()?;
    (channel.quantity == Quantity::IntervalEnergy).then(|| {
        (
            duration.as_i64().unwrap_or(i64::MAX / 2_000_000),
            channel.timestamp_reference == Some(TimestampReference::End),
        )
    })
}

// Accumulate through a complete output interval, never splitting an energy
// integration or losing the pair of samples that straddles the boundary.
struct Meter {
    history: History,
    next: DateTime,
    values: Vec<f64>,
}

const METER_BATCH: usize = 4096;

impl Meter {
    fn flush_through(&mut self, until: i64, step: i64) -> Result<()> {
        let mut left = instant_us(&self.next)?;
        while until - left >= step {
            let slots = ((until - left) / step).min(METER_BATCH as i64);
            let stop = datetime_utc(left + slots * step)?;
            let rows = self.history.convert(&self.next, &stop, step / 1_000_000)?;
            self.values.extend(
                rows.into_iter()
                    .map(|slot| slot.energy_wh.unwrap_or(f64::NAN) / 1000.0),
            );
            self.next = stop;
            left += slots * step;
        }
        self.history.trim_before(&self.next)
    }
}

pub(crate) fn check_query(start: &DateTime, end: &DateTime, seconds: i64) -> Result<()> {
    let span = instant_us(&to_local(end)?)? - instant_us(&to_local(start)?)?;
    if !(1..=31 * 86400 * 1_000_000).contains(&span) {
        return Err(DataError::value(
            "Energy queries require a positive range of at most 31 days.",
        ));
    }
    if seconds <= 0 {
        return Err(DataError::value(
            "Positive integer interval_seconds required.",
        ));
    }
    if span > seconds.saturating_mul(10_000_000_000) {
        return Err(DataError::value(
            "At most 10000 output intervals per query.",
        ));
    }
    Ok(())
}

fn count(start: &DateTime, end: &DateTime, interval: &Duration) -> Result<usize> {
    let delta = instant_us(end)? - instant_us(start)?;
    if delta < 0 {
        return Err(DataError::value(
            "end_datetime must be after start_datetime",
        ));
    }
    let step = duration_us(interval);
    if step <= 0 {
        return Err(DataError::value("interval must be positive"));
    }
    usize::try_from(delta / step + i64::from(delta % step != 0))
        .ok()
        .filter(|n| *n <= 2_000_000)
        .ok_or_else(|| DataError::not_supported("Too many meter intervals"))
}

impl Measurement {
    /// Measurement._energy_bounds for UTC microseconds: the store range with the configured
    /// context. With `keys` it also holds every overlap partner of an interval energy reading
    /// that touches the period. The source interval of such a reading, of duration `d`,
    /// intersects the period, and its partners start less than `d` before or after it:
    /// in (start - 2d, end + d) if a reading names the start, in (start - d, end + 2d) if it
    /// names the end.
    fn energy_bounds(&self, left: i64, right: i64, keys: &[String]) -> Result<Range<DbTimestamp>> {
        let (mut before, mut after) = (self.settings.context, self.settings.context);
        for key in keys {
            if let Some((duration, end)) = source_interval(self.energy_channel(key)?) {
                let twice = duration.saturating_mul(2);
                let reach = if end {
                    (duration, twice)
                } else {
                    (twice, duration)
                };
                (before, after) = (before.max(reach.0), after.max(reach.1));
            }
        }
        let us = |seconds: i64| seconds.saturating_mul(1_000_000);
        Ok(DbTimestamp::from_instant(left.saturating_sub(us(before)))
            ..DbTimestamp::from_instant(right.saturating_add(us(after)).saturating_add(1)))
    }

    pub(crate) fn histories(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
    ) -> Result<BTreeMap<String, History>> {
        if start.tz.is_none() || end.tz.is_none() {
            return Err(DataError::value("Explicit timezone required."));
        }
        let (left, right) = (instant_us(start)?, instant_us(end)?);
        if right <= left {
            return Err(DataError::value("Energy queries require a positive range."));
        }
        let mut data = BTreeMap::new();
        for key in keys {
            let history = History::new(
                self.energy_channel(key)?.clone(),
                self.energy_bounds(left, right, &[])?,
                (left, right),
            );
            data.insert(key.clone(), history);
        }
        let read = self.energy_bounds(left, right, keys)?;
        self.sequence
            .visit_records(Bound::At(read.start), Bound::At(read.end), |r| {
                let Some(dt) = r.date_time() else {
                    return Ok(());
                };
                for (key, h) in &mut data {
                    if let Some(value) = r.configured_value(key) {
                        h.push(key, r, dt, value)?;
                    }
                }
                Ok(())
            })?;
        for key in distinct_keys(keys) {
            if let Some(history) = data.get(&key) {
                history.warn_overlapping(&key)?;
            }
        }
        Ok(data)
    }

    /// Measurement.energy_intervals with quality and boundary context.
    ///
    /// # Errors
    /// Invalid channel, range or interval.
    pub fn energy_intervals(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
        seconds: i64,
    ) -> Result<Vec<EnergyInterval>> {
        check_query(start, end, seconds)?;
        self.histories(&[key.to_owned()], start, end)?
            .get(key)
            .ok_or_else(|| DataError::key(key))?
            .convert(start, end, seconds)
    }

    /// Measurement.meter_energy_kwh extends the final slot and preserves missing energy as NaN.
    ///
    /// # Errors
    /// Invalid window, nonintegral interval or energy conversion failure.
    pub fn meter_energy_kwh(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
        interval: &Duration,
    ) -> Result<Vec<(String, Vec<f64>)>> {
        self.meter_energy_kwh_limited(keys, start, end, interval, usize::MAX)
    }

    /// Convert in batches, charging only actual readings on the requested
    /// channels, including invalid readings and interpolation context.
    ///
    /// # Errors
    /// As for [Self::meter_energy_kwh], or more than `limit` input readings.
    pub fn meter_energy_kwh_limited(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
        interval: &Duration,
        limit: usize,
    ) -> Result<Vec<(String, Vec<f64>)>> {
        let step = duration_us(interval);
        if step <= 0 || step % 1_000_000 != 0 {
            return Err(DataError::value(
                "Interval must be a positive whole number of seconds.",
            ));
        }
        let seconds = step / 1_000_000;
        let size = count(start, end, interval)?;
        let keys = distinct_keys(keys);
        if size == 0 {
            return Ok(keys.into_iter().map(|k| (k, Vec::new())).collect());
        }
        if size.saturating_mul(keys.len()) > 10_000_000 {
            return Err(DataError::not_supported("Too many meter readings"));
        }
        let period_end = start.add(&Units {
            seconds: Num::Int(
                i64::try_from(size)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(seconds),
            ),
            ..Default::default()
        })?;
        let (left, right) = (instant_us(start)?, instant_us(&period_end)?);
        let mut meters = Vec::new();
        for key in &keys {
            let history = History::new(
                self.energy_channel(key)?.clone(),
                self.energy_bounds(left, right, &[])?,
                (left, right),
            );
            meters.push(Meter {
                history,
                next: start.clone(),
                values: Vec::new(),
            });
        }
        let read = self.energy_bounds(left, right, &keys)?;
        meter_readings(
            &mut self.sequence,
            &keys,
            read.start.instant(),
            read.end.instant(),
            limit,
            |i, row, dt, value| {
                let meter = &mut meters[i];
                meter.history.push(&keys[i], row, dt, value)?;
                if meter.history.stamps.len() >= METER_BATCH {
                    let settled = meter.history.settled(instant_us(dt)?);
                    meter.flush_through(settled.min(right), step)?;
                    // Do not retain samples after the requested period.
                    if settled > right {
                        meter.history.trim_before(dt)?;
                    }
                }
                Ok(())
            },
        )?;
        for (key, meter) in keys.iter().zip(&meters) {
            meter.history.warn_overlapping(key)?;
        }
        keys.into_iter()
            .zip(meters)
            .map(|(key, mut meter)| {
                meter.flush_through(right, step)?;
                Ok((key, meter.values))
            })
            .collect()
    }

    /// Measurement.load_total_kwh, with one hour as the default interval.
    ///
    /// # Errors
    /// Invalid period, interval or energy conversion error.
    pub fn load_total_kwh(
        &mut self,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        interval: Option<&Duration>,
    ) -> Result<Vec<f64>> {
        if (start.is_none() || end.is_none()) && self.sequence.db_count_records()? == 0 {
            return Ok(Vec::new());
        }
        let first = match start {
            Some(d) => Some(d.clone()),
            None => self.sequence.min_datetime()?,
        };
        let last = match end {
            Some(d) => Some(d.clone()),
            None => self
                .sequence
                .max_datetime()?
                .map(|d| {
                    d.add(&Units {
                        seconds: Num::Int(1),
                        ..Default::default()
                    })
                })
                .transpose()?,
        };
        let (Some(first), Some(last)) = (first, last) else {
            return Err(DataError::value(
                "Start and end datetimes are required for energy calculation",
            ));
        };
        let hour = Duration::from_seconds(Num::Int(3600))?;
        let interval = interval.unwrap_or(&hour);
        let size = count(&first, &last, interval)?;
        if size == 0 || self.settings.load_keys.is_empty() {
            return Ok(vec![f64::NAN; size]);
        }
        let mut total = vec![0.0; size];
        for (key, values) in
            self.meter_energy_kwh(&self.settings.load_keys.clone(), &first, &last, interval)?
        {
            let topic = format!("meter-unusable:{key}");
            if values.iter().all(|v| v.is_nan()) {
                self.sequence.warn_once(
                    Level::Warning,
                    vec![topic],
                    format_args!(
                        "Load meter '{key}' gives no usable energy for {} .. {} (no readings, \
                         resets or gaps longer than its gap limit, \
                         measurement.emr_max_gap_seconds or its channel's max_gap_seconds): the \
                         total load of this period is unknown.",
                        first.str()?,
                        last.str()?
                    ),
                );
            } else {
                self.sequence.warnings.remove(&topic);
            }
            for (sum, v) in total.iter_mut().zip(values) {
                *sum += v;
            }
        }
        Ok(total)
    }
}
