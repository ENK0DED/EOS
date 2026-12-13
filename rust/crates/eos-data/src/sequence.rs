//! `core/dataabc.py`: `DataSequence`, records ordered by date-time, with the record index
//! of `DatabaseRecordProtocolMixin` (`core/databaseabc.py`).
//!
//! Records are read in order of their [`DbTimestamp`] (whole UTC seconds); there is at most
//! one record per second, a record inserted into an occupied second is merged into the
//! one there. Python's `async` methods are plain methods here; the locks of the reference
//! serialize calls, which `&mut self` does.
//!
//! The configuration the reference reads is [`SequenceSettings`]; the clock and the local
//! zone are those of the `eos-time` context. Without a [`RecordStore`] the sequence is the
//! reference with its database closed (memory only). A store supplies missing windows
//! on demand. An explicit load reads the whole namespace.

use std::collections::{BTreeMap, BTreeSet};

use eos_coremodel::pyjson::{self, DumpsOptions, JsonDefault};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use eos_time::duration::Duration;
use eos_time::tz::TzArg;

use crate::error::{DataError, Result};
use crate::record::{DATE_TIME, DataRecord, RecordClass};
use crate::resample;
use crate::series::{Column, Series};
use crate::store::{MAX_RANGE_BYTES, RecordStore, batch_size, range_too_large};
use crate::timestamp::{
    Bound, DbTimestamp, TimeWindow, datetime_utc, floor_div, instant_us, iso_string, now,
    search_window, to_local,
};

const US_PER_SECOND: i64 = 1_000_000;

/// The configuration a sequence reads (`config.general.timezone`, `config.database.*`).
#[derive(Clone, Debug, Default)]
pub struct SequenceSettings {
    /// `config.general.timezone`; `None` is the local zone.
    pub timezone: Option<String>,
    /// `config.database.keep_duration_h`; `None` keeps records forever.
    pub keep_duration_h: Option<i64>,
    /// `config.database.autosave_interval_sec` (reported by `db_get_stats`).
    pub autosave_interval_sec: Option<i64>,
}

/// The arguments of `key_to_series` and `key_to_array` after `key`.
#[derive(Clone, Debug)]
pub struct SeriesQuery {
    /// `start_datetime`.
    pub start: Option<DateTime>,
    /// `end_datetime`.
    pub end: Option<DateTime>,
    /// `interval` (`None`: one hour).
    pub interval: Option<Duration>,
    /// `fill_method`: `ffill`, `bfill`, `linear`, `time`, `none` or `None`.
    pub fill_method: Option<String>,
    /// `resample_method`: `first`, `mean` (default) or `interval_mean`.
    pub resample_method: String,
    /// `dropna`.
    pub dropna: bool,
    /// `boundary`: `strict` or `context` (default).
    pub boundary: String,
    /// `align_to_interval`.
    pub align_to_interval: bool,
}

impl Default for SeriesQuery {
    fn default() -> Self {
        Self {
            start: None,
            end: None,
            interval: None,
            fill_method: None,
            resample_method: "mean".to_owned(),
            dropna: true,
            boundary: "context".to_owned(),
            align_to_interval: false,
        }
    }
}

/// `pd.isna(value)` of a record value.
#[must_use]
pub fn is_na(value: &Value) -> bool {
    match value {
        Value::None => true,
        Value::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// `to_duration(value)` of a duration.
///
/// # Errors
///
/// What `to_duration` raises.
pub fn normalize_duration(duration: &Duration) -> Result<Duration> {
    match to_duration(&Input::Duration(duration.clone()), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::runtime("to_duration returned text")),
    }
}

/// `to_duration(value, as_string="pandas")`.
fn pandas_freq(duration: &Duration) -> Result<String> {
    match to_duration(
        &Input::Duration(duration.clone()),
        &Input::Str("pandas".into()),
    )? {
        Formatted::Text(t) => Ok(t),
        Formatted::Value(_) => Err(DataError::runtime("to_duration returned a value")),
    }
}

/// The microseconds of a frequency string of `to_duration(..., as_string="pandas")`.
fn freq_us(freq: &str) -> Result<i64> {
    let (number, unit) = freq
        .find(|c: char| !c.is_ascii_digit())
        .map_or((freq, ""), |p| freq.split_at(p));
    let n: i64 = number
        .parse()
        .map_err(|_| DataError::value(format!("Invalid frequency: {freq}")))?;
    let unit_us = match unit {
        "h" => 3_600 * US_PER_SECOND,
        "min" => 60 * US_PER_SECOND,
        "s" => US_PER_SECOND,
        _ => return Err(DataError::value(format!("Invalid frequency: {freq}"))),
    };
    if n == 0 {
        return Err(DataError::value("Frequency must be positive"));
    }
    n.checked_mul(unit_us)
        .ok_or_else(|| DataError::not_supported(format!("frequency {freq}")))
}

/// A sequence of records of one record class.
pub struct DataSequence {
    class: RecordClass,
    namespace: String,
    records: Vec<DataRecord>,
    timestamps: Vec<DbTimestamp>,
    deleted: BTreeSet<DbTimestamp>,
    dirty: BTreeSet<DbTimestamp>,
    new: BTreeSet<DbTimestamp>,
    store: Option<Box<dyn RecordStore>>,
    // Most recent complete database window, including confirmed empty space.
    loaded: Option<(Bound, Bound)>,
    // A measurement restart deferred history that could not fit in one range.
    deferred_history: bool,
    // Out-of-order writes append to an indexed tail. Merge it before ordered reads.
    pending: BTreeMap<DbTimestamp, usize>,
    metadata: Vec<(String, String)>,
    /// The configuration the sequence reads.
    pub settings: SequenceSettings,
    /// `db_compact_tiers()`: (age threshold, target interval), shortest age first.
    pub compact_tiers: Vec<(Duration, Duration)>,
}

impl std::fmt::Debug for DataSequence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "DataSequence({}, {} records)",
            self.class.name(),
            self.records.len()
        )
    }
}

/// `DatabaseRecordProtocolMixin.db_compact_tiers()`: two hours to 15 minutes, 14 days to
/// one hour.
///
/// # Errors
///
/// None in practice (`to_duration` of fixed texts).
pub fn default_compact_tiers() -> Result<Vec<(Duration, Duration)>> {
    let d = |text: &str| -> Result<Duration> {
        match to_duration(&Input::Str(text.to_owned()), &Input::None)? {
            Formatted::Value(d) => Ok(d),
            Formatted::Text(_) => Err(DataError::runtime("to_duration returned text")),
        }
    };
    Ok(vec![
        (d("2 hours")?, d("15 minutes")?),
        (d("14 days")?, d("1 hour")?),
    ])
}

impl DataSequence {
    /// An empty sequence of `class` in the database namespace `namespace`, memory only.
    #[must_use]
    pub fn new(class: RecordClass, namespace: &str) -> Self {
        Self {
            class,
            namespace: namespace.to_owned(),
            records: Vec::new(),
            timestamps: Vec::new(),
            deleted: BTreeSet::new(),
            dirty: BTreeSet::new(),
            new: BTreeSet::new(),
            store: None,
            loaded: None,
            deferred_history: false,
            pending: BTreeMap::new(),
            metadata: Vec::new(),
            settings: SequenceSettings::default(),
            compact_tiers: default_compact_tiers().unwrap_or_default(),
        }
    }

    /// The sequence over a store (`db_enabled`); the records load at the first access.
    #[must_use]
    pub fn with_store(mut self, store: Box<dyn RecordStore>) -> Self {
        self.attach_store(Some(store));
        self
    }

    fn attach_store(&mut self, store: Option<Box<dyn RecordStore>>) {
        if let Some(config) = store.as_ref().and_then(|s| s.config()) {
            self.settings.keep_duration_h = config.keep_duration_h;
            self.settings.autosave_interval_sec = config.autosave_interval_sec;
        }
        self.metadata.clear();
        self.loaded = None;
        self.store = store;
    }

    /// Save to the previous backend and switch stores without discarding in-memory data.
    /// The next save copies the retained records into the new backend. If
    /// startup deferred an oversized history, stream its uncached rows first.
    ///
    /// # Errors
    /// If saving fails, the current store stays attached.
    pub fn replace_store(&mut self, store: Option<Box<dyn RecordStore>>) -> Result<()> {
        self.prepare_store(store)?();
        Ok(())
    }

    /// Flush the current store and prepare a replacement without detaching it.
    /// Call the returned function only when all namespaces are ready. Dropping
    /// it keeps the original binding, including any deferred history.
    ///
    /// # Errors
    /// A failed flush, deferred copy or target lookup leaves the source attached.
    pub fn prepare_store(
        &mut self,
        mut store: Option<Box<dyn RecordStore>>,
    ) -> Result<impl FnOnce() + '_> {
        self.db_save_records()?;
        let mut new = BTreeSet::new();
        if let Some(target) = store.as_mut() {
            if self.deferred_history {
                self.transfer_history(target.as_mut())?;
            }
            let empty = target.count_records(&self.namespace, Bound::Start, Bound::End)? == 0;
            for &ts in &self.timestamps {
                if empty
                    || target.count_records(
                        &self.namespace,
                        Bound::At(ts),
                        Bound::At(ts.after()),
                    )? == 0
                {
                    new.insert(ts);
                }
            }
        }
        Ok(move || {
            self.deferred_history &= store.is_some();
            self.attach_store(store);
            self.deleted.clear();
            self.new = new;
            self.dirty.extend(self.timestamps.iter().copied());
        })
    }

    fn transfer_history(&mut self, target: &mut dyn RecordStore) -> Result<()> {
        let batch = batch_size(target.config().as_ref());
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        self.visit_stored(Bound::Start, Bound::End, |seq, ts, dump, cost| {
            if seq.position(ts).is_some() {
                return Ok(());
            }
            seq.validate_stored(ts, &dump)?;
            bytes = bytes.saturating_add(cost);
            rows.push((ts, dump));
            if rows.len() == batch || bytes >= 16 << 20 {
                target.save_records(&seq.namespace, std::mem::take(&mut rows))?;
                bytes = 0;
            }
            Ok(())
        })?;
        if !rows.is_empty() {
            target.save_records(&self.namespace, rows)?;
        }
        Ok(())
    }

    /// `db_enabled`.
    #[must_use]
    pub fn db_enabled(&self) -> bool {
        self.store.is_some()
    }

    /// `db_namespace()`.
    #[must_use]
    pub fn db_namespace(&self) -> &str {
        &self.namespace
    }

    /// `record_class()`.
    #[must_use]
    pub fn record_class(&self) -> &RecordClass {
        &self.class
    }

    /// Replaces the record class (a new configuration with other configured keys); the
    /// records keep their values.
    pub fn set_record_class(&mut self, class: RecordClass) {
        self.class = class;
    }

    /// `record_keys`.
    #[must_use]
    pub fn record_keys(&self) -> Vec<String> {
        self.class.record_keys()
    }

    /// `record_keys_writable`.
    #[must_use]
    pub fn record_keys_writable(&self) -> Vec<String> {
        self.class.record_keys_writable()
    }

    /// `len(sequence)`: the records in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether no record is in memory.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The records in memory, in order (`sequence.records`).
    ///
    /// # Errors
    ///
    /// An error of the store at the first access.
    pub fn records(&mut self) -> Result<&[DataRecord]> {
        self.ensure_loaded()?;
        Ok(&self.records)
    }

    // ---------------------------------------------------------------- store

    fn ensure_loaded(&mut self) -> Result<()> {
        self.ensure_range(Bound::Start, Bound::End)
    }

    fn ensure_window(
        &mut self,
        start: Option<DbTimestamp>,
        end: Option<DbTimestamp>,
    ) -> Result<()> {
        if start.is_none() && end.is_none() && self.fetch_initial(None)? {
            self.order_records();
            return Ok(());
        }
        self.ensure_range(
            start.map_or(Bound::Start, Bound::At),
            end.map_or(Bound::End, Bound::At),
        )
    }

    fn ensure_range(&mut self, start: Bound, end: Bound) -> Result<()> {
        self.fetch(start, end)?;
        self.order_records();
        Ok(())
    }

    fn validate_stored(&self, ts: DbTimestamp, dump: &Value) -> Result<DataRecord> {
        let record = self.class.validate(dump)?;
        if DbTimestamp::from_datetime(&self.require_date_time(&record)?)? != ts {
            return Err(DataError::value(
                "Stored timestamp does not match record date_time",
            ));
        }
        Ok(record)
    }

    // Let the visitor update the index without borrowing the store twice.
    // Restore the handle before propagating any error from a page or visitor.
    fn visit_stored(
        &mut self,
        start: Bound,
        end: Bound,
        mut visit: impl FnMut(&mut Self, DbTimestamp, Value, usize) -> Result<()>,
    ) -> Result<()> {
        let Some(mut store) = self.store.take() else {
            return Ok(());
        };
        let namespace = self.namespace.clone();
        let result = store.visit_range(&namespace, start, end, &mut |ts, dump, cost| {
            visit(self, ts, dump, cost)
        });
        self.store = Some(store);
        result
    }

    fn fetch(&mut self, start: Bound, end: Bound) -> Result<()> {
        if self.store.is_none()
            || start >= end
            || self.loaded.is_some_and(|(lo, hi)| lo <= start && end <= hi)
        {
            return Ok(());
        }
        // Only append while scanning. A late I/O or validation error can then
        // roll back the entire request without staging another history in RAM.
        let before = self.records.len();
        let mut remaining = MAX_RANGE_BYTES;
        let result = self.visit_stored(start, end, |seq, ts, dump, cost| {
            remaining = remaining.checked_sub(cost).ok_or_else(range_too_large)?;
            if seq.deleted.contains(&ts) || seq.position(ts).is_some() {
                return Ok(());
            }
            let record = seq.validate_stored(ts, &dump)?;
            seq.append(ts, record);
            Ok(())
        });
        if let Err(error) = result {
            self.records.truncate(before);
            for ts in self.timestamps.drain(before..) {
                self.pending.remove(&ts);
            }
            return Err(error);
        }
        self.loaded = Some(match self.loaded {
            Some((lo, hi)) if lo <= end && start <= hi => (lo.min(start), hi.max(end)),
            _ => (start, end),
        });
        if self.loaded == Some((Bound::Start, Bound::End)) {
            self.deferred_history = false;
        }
        Ok(())
    }

    /// Keep a measurement database available after a full read exceeded the
    /// range budget. Never label the partial cache as a complete history.
    pub(crate) fn defer_history(&mut self) -> Result<()> {
        if let Some(ts) = self.stored_edge(Bound::Start, Bound::End, true)? {
            self.fetch_point(ts)?;
        }
        self.deferred_history = true;
        Ok(())
    }

    fn fetch_initial(&mut self, center: Option<DbTimestamp>) -> Result<bool> {
        if self.loaded.is_some() {
            return Ok(false);
        }
        let Some(hours) = self
            .store
            .as_ref()
            .and_then(|s| s.config())
            .and_then(|c| c.initial_load_window_h)
        else {
            return Ok(false);
        };
        let target = match center {
            Some(ts) => ts,
            None => DbTimestamp::from_datetime(&now()?)?,
        };
        let half = hours
            .checked_mul(1800)
            .ok_or_else(|| DataError::value("Initial load window is too large"))?;
        let lo = DbTimestamp(target.0.saturating_sub(half));
        let hi = DbTimestamp(target.0.saturating_add(half));
        lo.to_datetime()?;
        hi.to_datetime()?;
        self.fetch(Bound::At(lo), Bound::At(hi))?;
        if lo == hi {
            self.loaded = Some((Bound::At(lo), Bound::At(hi)));
        }
        Ok(true)
    }

    fn fetch_point(&mut self, ts: DbTimestamp) -> Result<()> {
        if self.position(ts).is_none() && !self.deleted.contains(&ts) {
            self.fetch(Bound::At(ts), Bound::At(ts.after()))?;
        }
        Ok(())
    }

    fn append(&mut self, ts: DbTimestamp, record: DataRecord) {
        if !self.pending.is_empty() || self.timestamps.last().is_some_and(|last| *last > ts) {
            self.pending.insert(ts, self.timestamps.len());
        }
        self.timestamps.push(ts);
        self.records.push(record);
    }

    fn order_records(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        self.pending.clear();
        let mut rows: Vec<_> = self
            .timestamps
            .drain(..)
            .zip(self.records.drain(..))
            .collect();
        rows.sort_unstable_by_key(|(ts, _)| *ts);
        for (ts, record) in rows {
            self.timestamps.push(ts);
            self.records.push(record);
        }
    }

    // ---------------------------------------------------------------- validation

    /// `_validate_key`.
    ///
    /// # Errors
    ///
    /// `KeyError("Key '<key>' is not in record keys: [...]")`.
    pub fn validate_key(&self, key: &str) -> Result<()> {
        if self.class.has_key(key) {
            return Ok(());
        }
        Err(DataError::key(format!(
            "Key '{key}' is not in record keys: {}",
            py_list(&self.record_keys())
        )))
    }

    /// `_validate_key_writable`.
    ///
    /// # Errors
    ///
    /// `KeyError("Key '<key>' is not in writable record keys: [...]")`.
    pub fn validate_key_writable(&self, key: &str) -> Result<()> {
        if self.class.has_writable_key(key) {
            return Ok(());
        }
        Err(DataError::key(format!(
            "Key '{key}' is not in writable record keys: {}",
            py_list(&self.record_keys_writable())
        )))
    }

    /// `_validate_record`: the class name, then `record.date_time = to_datetime(record.date_time)`.
    ///
    /// # Errors
    ///
    /// `ValueError("Value must be an instance of `<class>`.")`, the errors of `to_datetime`.
    fn validate_record(&self, record: &mut DataRecord) -> Result<()> {
        if record.class_name() != self.class.name() {
            return Err(DataError::value(format!(
                "Value must be an instance of `{}`.",
                self.class.name()
            )));
        }
        let dt = match record.date_time() {
            Some(dt) => to_local(dt)?,
            None => now()?,
        };
        self.class.set(record, DATE_TIME, from_datetime(dt))
    }

    fn require_date_time(&self, record: &DataRecord) -> Result<DateTime> {
        record.date_time().cloned().ok_or_else(|| {
            DataError::value(format!(
                "Database records require a datetime (namespace='{}', got {})",
                self.namespace,
                record.0.repr()
            ))
        })
    }

    // ---------------------------------------------------------------- index

    fn position(&self, ts: DbTimestamp) -> Option<usize> {
        self.pending.get(&ts).copied().or_else(|| {
            self.timestamps[..self.timestamps.len() - self.pending.len()]
                .binary_search(&ts)
                .ok()
        })
    }

    /// Half-open database window for measurement queries.
    pub(crate) fn records_between(
        &mut self,
        start: DbTimestamp,
        end: DbTimestamp,
    ) -> Result<&[DataRecord]> {
        self.ensure_range(Bound::At(start), Bound::At(end))?;
        Ok(&self.records[self.range_positions(Some(start), Some(end))])
    }

    fn range_positions(
        &self,
        start: Option<DbTimestamp>,
        end: Option<DbTimestamp>,
    ) -> std::ops::Range<usize> {
        let lo = start.map_or(0, |s| self.timestamps.partition_point(|t| *t < s));
        let hi = end.map_or(self.timestamps.len(), |e| {
            self.timestamps.partition_point(|t| *t < e)
        });
        lo..hi.max(lo)
    }

    /// `db_get_record(target, time_window=..., record_filter=...)`: the position of the
    /// record at or nearest to `target`.
    fn find(
        &mut self,
        target: DbTimestamp,
        window: &TimeWindow,
        filter: &dyn Fn(&RecordClass, &DataRecord) -> bool,
    ) -> Result<Option<usize>> {
        let (search_start, search_end, half) = match window {
            TimeWindow::Exact => {
                self.fetch_point(target)?;
                return Ok(self
                    .position(target)
                    .filter(|p| filter(&self.class, &self.records[*p])));
            }
            TimeWindow::Unbound => {
                self.fetch_initial(Some(target))?;
                self.fetch_point(target)?;
                // Unbounded callers have no record filter, so only two neighbours
                // can be candidates, even when the initial window was empty.
                if self.position(target).is_none() {
                    let before = self.db_previous_timestamp(target)?;
                    let after = self.db_next_timestamp(target)?;
                    for ts in [before, after].into_iter().flatten() {
                        self.fetch_point(ts)?;
                    }
                }
                self.order_records();
                (Bound::Start, Bound::End, None)
            }
            TimeWindow::Width(width) => {
                let width = normalize_duration(width)?;
                let (s, e) = search_window(target, &width)?;
                self.ensure_range(Bound::At(s), Bound::At(e.after()))?;
                (
                    Bound::At(s),
                    Bound::At(e),
                    Some(width.total_seconds() / 2.0),
                )
            }
        };
        let accepted = |pos: usize| {
            self.records
                .get(pos)
                .is_some_and(|r| filter(&self.class, r))
        };
        let exact = self.position(target);
        if let Some(p) = exact.filter(|p| accepted(*p)) {
            return Ok(Some(p));
        }
        let in_window = |i: isize| -> bool {
            usize::try_from(i)
                .ok()
                .and_then(|i| self.timestamps.get(i))
                .is_some_and(|ts| search_start <= Bound::At(*ts) && search_end >= Bound::At(*ts))
        };
        let mut after =
            isize::try_from(self.timestamps.partition_point(|t| *t < target)).unwrap_or(isize::MAX);
        let mut before = after - 1;
        while in_window(after) && !accepted(usize::try_from(after).unwrap_or(0)) {
            after += 1;
        }
        while in_window(before) && !accepted(usize::try_from(before).unwrap_or(0)) {
            before -= 1;
        }
        let target_us = target.instant();
        let mut best: Option<(usize, f64)> = None;
        for i in [after, before] {
            if !in_window(i) {
                continue;
            }
            let pos = usize::try_from(i).unwrap_or(0);
            let Some(record) = self.records.get(pos) else {
                continue;
            };
            let dt = self.require_date_time(record)?;
            #[allow(clippy::cast_precision_loss)]
            let distance = ((instant_us(&dt)? - target_us) as f64 / 1e6).abs();
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some((pos, distance));
            }
        }
        let Some((pos, distance)) = best else {
            return Ok(None);
        };
        if let Some(half) = half
            && distance > half
        {
            return Ok(None);
        }
        Ok(Some(pos))
    }

    fn insert_new(&mut self, record: DataRecord, mark_dirty: bool) -> Result<()> {
        let dt = self.require_date_time(&record)?;
        let ts = DbTimestamp::from_datetime(&dt)?;
        self.fetch_point(ts)?;
        if self.position(ts).is_some() {
            return Err(DataError::value(format!(
                "Duplicate timestamp {} -> {ts}",
                dt.str()?
            )));
        }
        let restored = self.deleted.remove(&ts);
        self.append(ts, record);
        if mark_dirty {
            self.dirty.insert(ts);
            if !restored {
                self.new.insert(ts);
            }
        }
        Ok(())
    }

    fn mark_dirty(&mut self, pos: usize) {
        if let Some(ts) = self.timestamps.get(pos) {
            self.dirty.insert(*ts);
        }
    }

    // ---------------------------------------------------------------- state

    /// `db_timestamp_range()`.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_timestamp_range(&mut self) -> Result<(Option<DbTimestamp>, Option<DbTimestamp>)> {
        self.order_records();
        let mut min = self.timestamps.first().copied();
        let mut max = self.timestamps.last().copied();
        if let Some(store) = self.store.as_mut() {
            if let Some(ts) = store.edge(&self.namespace, Bound::Start, Bound::End, false)? {
                min = Some(min.map_or(ts, |m| m.min(ts)));
            }
            if let Some(ts) = store.edge(&self.namespace, Bound::Start, Bound::End, true)? {
                max = Some(max.map_or(ts, |m| m.max(ts)));
            }
        }
        Ok((min, max))
    }

    fn in_config_zone(&self, ts: DbTimestamp) -> Result<DateTime> {
        let zone = match &self.settings.timezone {
            Some(name) => TzArg::Name(name.clone()),
            None => TzArg::Local,
        };
        Ok(ts.to_datetime()?.in_timezone(&zone)?)
    }

    /// `min_datetime()`: the first date-time in the configured zone.
    ///
    /// # Errors
    ///
    /// An error of the store or of the zone.
    pub fn min_datetime(&mut self) -> Result<Option<DateTime>> {
        match self.db_timestamp_range()?.0 {
            Some(ts) => Ok(Some(self.in_config_zone(ts)?)),
            None => Ok(None),
        }
    }

    /// `max_datetime()`: the last date-time in the configured zone.
    ///
    /// # Errors
    ///
    /// An error of the store or of the zone.
    pub fn max_datetime(&mut self) -> Result<Option<DateTime>> {
        match self.db_timestamp_range()?.1 {
            Some(ts) => Ok(Some(self.in_config_zone(ts)?)),
            None => Ok(None),
        }
    }

    /// `db_previous_timestamp(ts)`: the largest timestamp before `ts`.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_previous_timestamp(&mut self, ts: DbTimestamp) -> Result<Option<DbTimestamp>> {
        self.order_records();
        let idx = self.timestamps.partition_point(|t| *t < ts);
        let memory = idx
            .checked_sub(1)
            .and_then(|i| self.timestamps.get(i).copied());
        let start = memory.map_or(Bound::Start, |t| Bound::At(t.after()));
        Ok(self.stored_edge(start, Bound::At(ts), true)?.or(memory))
    }

    /// `db_next_timestamp(ts)`: the smallest timestamp after `ts`.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_next_timestamp(&mut self, ts: DbTimestamp) -> Result<Option<DbTimestamp>> {
        self.order_records();
        let idx = self.timestamps.partition_point(|t| *t <= ts);
        let memory = self.timestamps.get(idx).copied();
        let end = memory.map_or(Bound::End, Bound::At);
        Ok(self
            .stored_edge(Bound::At(ts.after()), end, false)?
            .or(memory))
    }

    fn stored_edge(
        &mut self,
        mut start: Bound,
        mut end: Bound,
        reverse: bool,
    ) -> Result<Option<DbTimestamp>> {
        let Some(store) = self.store.as_mut() else {
            return Ok(None);
        };
        while start < end {
            let Some(ts) = store.edge(&self.namespace, start, end, reverse)? else {
                break;
            };
            if !self.deleted.contains(&ts) {
                return Ok(Some(ts));
            }
            if reverse {
                end = Bound::At(ts);
            } else {
                start = Bound::At(ts.after());
            }
        }
        Ok(None)
    }

    // ---------------------------------------------------------------- lookup

    /// `get_by_datetime(target, time_window=...)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a naive date-time or a negative window; an error of the store.
    pub fn get_by_datetime(
        &mut self,
        target: &DateTime,
        time_window: Option<&Duration>,
    ) -> Result<Option<&DataRecord>> {
        let ts = DbTimestamp::from_datetime(target)?;
        let window = time_window.map_or(TimeWindow::Exact, |d| {
            TimeWindow::Width(Box::new(d.clone()))
        });
        let pos = self.find(ts, &window, &|_, _| true)?;
        Ok(pos.and_then(|p| self.records.get(p)))
    }

    /// `get_nearest_by_datetime(target, time_window=...)`; no window searches all records.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::get_by_datetime`].
    pub fn get_nearest_by_datetime(
        &mut self,
        target: &DateTime,
        time_window: Option<&Duration>,
    ) -> Result<Option<&DataRecord>> {
        let ts = DbTimestamp::from_datetime(target)?;
        let window = time_window.map_or(TimeWindow::Unbound, |d| {
            TimeWindow::Width(Box::new(d.clone()))
        });
        let pos = self.find(ts, &window, &|_, _| true)?;
        Ok(pos.and_then(|p| self.records.get(p)))
    }

    // ---------------------------------------------------------------- insert and update

    /// `insert_by_datetime(record)`: inserts the record, or merges its set fields into the
    /// record in its second.
    ///
    /// # Errors
    ///
    /// `ValueError` for a record of another class, the errors of `to_datetime` and of the
    /// validation of merged fields.
    pub fn insert_by_datetime(&mut self, mut record: DataRecord) -> Result<()> {
        self.validate_record(&mut record)?;
        let dt = self.require_date_time(&record)?;
        let ts = DbTimestamp::from_datetime(&dt)?;
        match self.find(ts, &TimeWindow::Exact, &|_, _| true)? {
            Some(pos) => {
                let fields = self.class.dump_unset(&record)?;
                for (field, value) in fields {
                    if !self.class.has_writable_key(&field) {
                        continue;
                    }
                    if let Some(existing) = self.records.get_mut(pos) {
                        self.class.set(existing, &field, value)?;
                    }
                }
                self.mark_dirty(pos);
                Ok(())
            }
            None => self.insert_new(record, true),
        }
    }

    /// The position of the record in the second of `date` (exact match), loading first.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn position_at(&mut self, date: &DateTime) -> Result<Option<usize>> {
        let ts = DbTimestamp::from_datetime(date)?;
        self.find(ts, &TimeWindow::Exact, &|_, _| true)
    }

    /// The record at a position (after [`DataSequence::position_at`]).
    #[must_use]
    pub fn record_at(&self, pos: usize) -> Option<&DataRecord> {
        self.records.get(pos)
    }

    /// Changes the record at a position with `change` and marks it dirty (for the
    /// measurement merge of `sample_quality`).
    ///
    /// # Errors
    ///
    /// What `change` returns.
    pub fn modify_at(
        &mut self,
        pos: usize,
        change: impl FnOnce(&RecordClass, &mut DataRecord) -> Result<()>,
    ) -> Result<()> {
        let class = self.class.clone();
        if let Some(record) = self.records.get_mut(pos) {
            change(&class, record)?;
        }
        self.mark_dirty(pos);
        Ok(())
    }

    /// `update_value(date, values)` (the forms `(key, value)`, `{...}` and keywords give
    /// the same list of pairs).
    ///
    /// # Errors
    ///
    /// `KeyError` for a key that is not writable; the validation errors of the fields;
    /// `TypeError` when the pairs name `date_time` and no record is at `date`.
    pub fn update_value(&mut self, date: &DateTime, values: Vec<(String, Value)>) -> Result<()> {
        for (key, _) in &values {
            self.validate_key_writable(key)?;
        }
        let ts = DbTimestamp::from_datetime(date)?;
        match self.find(ts, &TimeWindow::Exact, &|_, _| true)? {
            None => {
                if values.iter().any(|(k, _)| k == DATE_TIME) {
                    return Err(self.multiple_values(DATE_TIME));
                }
                let mut data = vec![(DATE_TIME.to_owned(), from_datetime(date.clone()))];
                data.extend(values);
                let record = self.class.create(data)?;
                self.insert_new(record, true)
            }
            Some(pos) => {
                for (key, value) in values {
                    if let Some(record) = self.records.get_mut(pos) {
                        self.class.set(record, &key, value)?;
                    }
                }
                self.mark_dirty(pos);
                Ok(())
            }
        }
    }

    /// `TypeError` of `RecordClass(date_time=..., **{"date_time": ...})`.
    #[must_use]
    pub fn multiple_values(&self, key: &str) -> DataError {
        let model = &self.class.model;
        let qualname = model.qualname.clone().unwrap_or_else(|| model.name.clone());
        let name = match &model.module {
            Some(module) => format!("{module}.{qualname}"),
            None => qualname,
        };
        DataError::type_error(format!(
            "{name}() got multiple values for keyword argument '{key}'"
        ))
    }

    fn upsert_key(&mut self, date: &DateTime, key: &str, value: Value) -> Result<()> {
        let ts = DbTimestamp::from_datetime(date)?;
        match self.find(ts, &TimeWindow::Exact, &|_, _| true)? {
            None => {
                let data = if key == DATE_TIME {
                    vec![(DATE_TIME.to_owned(), value)]
                } else {
                    vec![
                        (DATE_TIME.to_owned(), from_datetime(date.clone())),
                        (key.to_owned(), value),
                    ]
                };
                let record = self.class.create(data)?;
                self.insert_new(record, true)
            }
            Some(pos) => {
                if let Some(record) = self.records.get_mut(pos) {
                    self.class.set(record, key, value)?;
                }
                self.mark_dirty(pos);
                Ok(())
            }
        }
    }

    /// `key_from_lists(key, dates, values)`.
    ///
    /// # Errors
    ///
    /// `KeyError` for a key that is not writable, `IndexError` when `values` is shorter
    /// than `dates` (after the pairs before), the validation errors of the field.
    pub fn key_from_lists(
        &mut self,
        key: &str,
        dates: &[DateTime],
        values: &[Value],
    ) -> Result<()> {
        self.validate_key_writable(key)?;
        for (i, date) in dates.iter().enumerate() {
            let value = values
                .get(i)
                .cloned()
                .ok_or_else(|| DataError::new("IndexError", "list index out of range"))?;
            self.upsert_key(date, key, value)?;
        }
        Ok(())
    }

    /// `key_from_series(key, series)`.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::key_from_lists`].
    pub fn key_from_series(&mut self, key: &str, series: &Series) -> Result<()> {
        self.validate_key_writable(key)?;
        for (us, value) in series.items() {
            let date = to_local(&datetime_utc(us)?)?;
            self.upsert_key(&date, key, value)?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- key access

    fn bound_ts(dt: Option<&DateTime>) -> Result<Option<DbTimestamp>> {
        dt.map(DbTimestamp::from_datetime).transpose()
    }

    fn value_of(&self, record: &DataRecord, key: &str) -> Result<Value> {
        match self.class.get(record, key) {
            Ok(v) => Ok(v),
            Err(e) if e.class == "AttributeError" => Ok(Value::None),
            Err(e) => Err(e),
        }
    }

    /// `key_to_dict(key, start, end, dropna)`: ISO texts (`to_datetime(dt, as_string=True)`)
    /// to values.
    ///
    /// # Errors
    ///
    /// `KeyError` for an unknown key; errors of the store and of computed fields.
    pub fn key_to_dict(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
    ) -> Result<Vec<(String, Value)>> {
        self.validate_key(key)?;
        let (s, e) = (Self::bound_ts(start)?, Self::bound_ts(end)?);
        self.ensure_window(s, e)?;
        let mut out = Vec::new();
        for pos in self.range_positions(s, e) {
            let Some(record) = self.records.get(pos) else {
                continue;
            };
            let Some(dt) = record.date_time() else {
                continue;
            };
            let value = self.value_of(record, key)?;
            if dropna && is_na(&value) {
                continue;
            }
            out.push((iso_string(dt)?, value));
        }
        Ok(out)
    }

    /// `key_to_value(key, target, time_window)`: the value of the nearest record that has
    /// one (exact match without a window; of two equally near the later).
    ///
    /// # Errors
    ///
    /// `KeyError` for an unknown key; `ValueError` for a negative window.
    pub fn key_to_value(
        &mut self,
        key: &str,
        target: &DateTime,
        time_window: Option<&Duration>,
    ) -> Result<Value> {
        self.validate_key(key)?;
        let ts = DbTimestamp::from_datetime(&to_local(target)?)?;
        let window = time_window.map_or(TimeWindow::Exact, |d| {
            TimeWindow::Width(Box::new(d.clone()))
        });
        let key_owned = key.to_owned();
        let filter = move |class: &RecordClass, record: &DataRecord| {
            !is_na(&class.get_or_none(record, &key_owned))
        };
        let pos = self.find(ts, &window, &filter)?;
        Ok(match pos.and_then(|p| self.records.get(p)) {
            Some(record) => self.value_of(record, key)?,
            None => Value::None,
        })
    }

    /// `key_to_lists(key, start, end, dropna)`.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::key_to_dict`].
    pub fn key_to_lists(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
    ) -> Result<(Vec<DateTime>, Vec<Value>)> {
        self.validate_key(key)?;
        let (s, e) = (Self::bound_ts(start)?, Self::bound_ts(end)?);
        self.ensure_window(s, e)?;
        let mut dates = Vec::new();
        let mut values = Vec::new();
        for pos in self.range_positions(s, e) {
            let Some(record) = self.records.get(pos) else {
                continue;
            };
            let Some(dt) = record.date_time() else {
                continue;
            };
            let value = self.value_of(record, key)?;
            if dropna && is_na(&value) {
                continue;
            }
            dates.push(dt.clone());
            values.push(value);
        }
        Ok((dates, values))
    }

    /// `key_to_raw_series(key, start, end, dropna)`.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::key_to_dict`].
    pub fn key_to_raw_series(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
    ) -> Result<Series> {
        let start = start.map(to_local).transpose()?;
        let end = end.map(to_local).transpose()?;
        let (dates, values) = self.key_to_lists(key, start.as_ref(), end.as_ref(), dropna)?;
        let index = dates.iter().map(instant_us).collect::<Result<Vec<_>>>()?;
        Ok(Series::new(
            Some(key.to_owned()),
            index,
            Column::infer(values),
        ))
    }

    /// `key_to_series(key, ...)`: the values resampled to `interval` (see the module
    /// documentation of [`crate::resample`]).
    ///
    /// # Errors
    ///
    /// `ValueError("Unsupported fill method: ...")` (and resample method, boundary mode),
    /// `KeyError` for an unknown key, the errors of `to_duration`, `NotSupported` for more
    /// than [`resample::MAX_BINS`] bins.
    #[allow(clippy::too_many_lines)]
    pub fn key_to_series(&mut self, key: &str, query: &SeriesQuery) -> Result<Series> {
        let fill = query.fill_method.as_deref();
        if !matches!(
            fill,
            None | Some("ffill" | "bfill" | "linear" | "time" | "none")
        ) {
            return Err(DataError::value(format!(
                "Unsupported fill method: {}",
                fill.unwrap_or("None")
            )));
        }
        let method = query.resample_method.as_str();
        if !matches!(method, "first" | "mean" | "interval_mean") {
            return Err(DataError::value(format!(
                "Unsupported resample method: {method}"
            )));
        }
        if !matches!(query.boundary.as_str(), "strict" | "context") {
            return Err(DataError::value(format!(
                "Unsupported boundary mode: {}",
                query.boundary
            )));
        }
        let start = query.start.as_ref().map(to_local).transpose()?;
        let end = query.end.as_ref().map(to_local).transpose()?;
        let (interval, freq) = match &query.interval {
            None => (
                match to_duration(&Input::Str("1 hour".into()), &Input::None)? {
                    Formatted::Value(d) => d,
                    Formatted::Text(_) => return Err(DataError::runtime("to_duration")),
                },
                "1h".to_owned(),
            ),
            Some(d) => {
                let d = normalize_duration(d)?;
                let freq = pandas_freq(&d)?;
                (d, freq)
            }
        };
        let freq = freq_us(&freq)?;
        let mut query_start = start.clone();
        let mut query_end = end.clone();
        if query.boundary == "context" {
            if let Some(qs) = &query_start {
                let ts = DbTimestamp::from_datetime(qs)?;
                if let Some(prev) = self.db_previous_timestamp(ts)? {
                    query_start = Some(prev.to_datetime()?);
                }
            }
            if let Some(e) = &end {
                let ts = DbTimestamp::from_datetime(e)?;
                let one = eos_time::datetime::Units {
                    seconds: eos_time::timedelta::Num::Int(1),
                    ..eos_time::datetime::Units::default()
                };
                query_end = Some(match self.db_next_timestamp(ts)? {
                    None => e.add(&one)?,
                    Some(next) => next.to_datetime()?.add(&one)?,
                });
            }
        }
        let raw =
            self.key_to_raw_series(key, query_start.as_ref(), query_end.as_ref(), query.dropna)?;
        let resample_start: Option<i64> = match &start {
            Some(s) => Some(instant_us(s)?),
            None => raw.index.first().copied(),
        };
        let (mut index, mut values) = (raw.index, raw.values);
        if index.is_empty() {
            let dummy = match (&start, &end) {
                (Some(s), _) => s.clone(),
                (None, Some(e)) => e.clone(),
                (None, None) => now()?,
            };
            index = vec![instant_us(&dummy)?];
            values = Column::Object(vec![Value::None]);
        }
        if let Some(qs) = &query_start {
            let qs_us = instant_us(qs)?;
            let start_index = index.partition_point(|t| *t < qs_us);
            if start_index == 0 {
                let prepend_at = instant_us(&qs.minus_duration(&interval)?)?;
                let first = values.take(&[0]);
                index.insert(0, prepend_at);
                values = first.concat(&values);
            } else if start_index > 1 {
                let keep: Vec<usize> = (start_index - 1..index.len()).collect();
                index = keep.iter().filter_map(|p| index.get(*p).copied()).collect();
                values = values.take(&keep);
            }
        }
        if let Some(qe) = &query_end {
            let qe_us = instant_us(qe)?;
            if index.last().is_some_and(|last| *last < qe_us) {
                let last = values.take(&[values.len().saturating_sub(1)]);
                index.push(qe_us);
                values = values.concat(&last);
            }
        }
        let origin = match resample_start {
            Some(rs) if query.align_to_interval => {
                let interval_sec = crate::timestamp::int_of_seconds(interval.total_seconds())?;
                if interval_sec > 0 {
                    // `int(resample_start.timestamp())` truncates toward zero.
                    let start_dt = datetime_utc(rs)?;
                    let epoch = crate::timestamp::int_of_seconds(start_dt.timestamp()?)?;
                    floor_div(epoch, interval_sec)
                        .checked_mul(interval_sec)
                        .and_then(|v| v.checked_mul(US_PER_SECOND))
                        .ok_or_else(|| DataError::not_supported("interval alignment overflow"))?
                } else {
                    rs
                }
            }
            Some(rs) => rs,
            // origin "start_day": midnight (UTC) of the first instant.
            None => index.first().map_or(0, |t| {
                floor_div(*t, 86_400 * US_PER_SECOND) * 86_400 * US_PER_SECOND
            }),
        };
        let numeric = values.to_numeric();
        let resampled = match method {
            "first" => resample::first(&index, &numeric, freq, origin)?,
            "mean" => resample::mean(&index, &numeric, freq, origin)?,
            _ => resample::interval_mean(&index, &numeric, freq, origin)?,
        };
        let filled = match fill.unwrap_or("time") {
            "linear" | "time" => resample::interpolate_time(&resampled.index, &resampled.values),
            "ffill" => resample::ffill(&resampled.values),
            "bfill" => resample::bfill(&resampled.values),
            _ => resampled.values,
        };
        let (mut out_index, mut out_values) = (resampled.index, filled);
        if let Some(s) = &start
            && !out_index.is_empty()
        {
            (out_index, out_values) =
                resample::truncate(&out_index, &out_values, Some(instant_us(s)?), None);
        }
        if let Some(e) = &end
            && !out_index.is_empty()
        {
            let after = instant_us(e)? - US_PER_SECOND;
            (out_index, out_values) =
                resample::truncate(&out_index, &out_values, None, Some(after));
        }
        Ok(Series::new(Some(key.to_owned()), out_index, out_values))
    }

    /// `key_to_array(key, ...)`: the values of `key_to_series`, a float array with NaN as
    /// an object array with `None`.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::key_to_series`].
    pub fn key_to_array(&mut self, key: &str, query: &SeriesQuery) -> Result<Column> {
        Ok(self.key_to_series(key, query)?.values.to_array())
    }

    // ---------------------------------------------------------------- deletion

    fn delete_range(&mut self, start: Bound, end: Bound) -> Result<usize> {
        self.ensure_range(start, end)?;
        let lo = self.timestamps.partition_point(|ts| Bound::At(*ts) < start);
        let hi = self
            .timestamps
            .partition_point(|ts| Bound::At(*ts) < end)
            .max(lo);
        self.records.drain(lo..hi);
        for ts in self.timestamps.drain(lo..hi) {
            // Keep a pending insert in the logical count until its matching
            // deletion is flushed. A re-insert cancels the tombstone.
            self.deleted.insert(ts);
            self.dirty.remove(&ts);
        }
        Ok(hi - lo)
    }

    /// `delete_by_datetime(start, end)`: deletes the records in `[start, end)`; returns how
    /// many.
    ///
    /// # Errors
    ///
    /// `ValueError` for a naive date-time; an error of the store.
    pub fn delete_by_datetime(
        &mut self,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
    ) -> Result<usize> {
        let s = Self::bound_ts(start)?.map_or(Bound::Start, Bound::At);
        let e = Self::bound_ts(end)?.map_or(Bound::End, Bound::At);
        self.delete_range(s, e)
    }

    /// `key_delete_by_datetime(key, start, end)`: clears the key in the records of
    /// `[start, end)`.
    ///
    /// # Errors
    ///
    /// `KeyError` for a key that is not writable; the validation error of a field that
    /// takes no `None`.
    pub fn key_delete_by_datetime(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
    ) -> Result<()> {
        self.validate_key_writable(key)?;
        let (s, e) = (Self::bound_ts(start)?, Self::bound_ts(end)?);
        self.ensure_window(s, e)?;
        let is_field = self.class.model.fields.iter().any(|f| f.name == key);
        let class = self.class.clone();
        for pos in self.range_positions(s, e) {
            let Some(record) = self.records.get_mut(pos) else {
                continue;
            };
            if is_field {
                if matches!(class.get_or_none(record, key), Value::None) {
                    continue;
                }
            } else if record.configured_value(key).is_none() {
                continue;
            }
            class.delete(record, key)?;
            self.mark_dirty(pos);
        }
        Ok(())
    }

    // ---------------------------------------------------------------- dict and JSON

    /// `to_dict()`: `{"records": [record.model_dump(), ...]}`.
    ///
    /// # Errors
    ///
    /// The exception of a computed field; an error of the store.
    pub fn to_dict(&mut self) -> Result<Value> {
        self.ensure_loaded()?;
        let records = self
            .records
            .iter()
            .map(|r| self.class.dump(r))
            .collect::<Result<Vec<_>>>()?;
        Ok(Value::Dict(Dict::from_str_pairs(vec![(
            "records".to_owned(),
            Value::List(records),
        )])))
    }

    /// `to_json()`: `json.dumps(to_dict(), default=str)`.
    ///
    /// # Errors
    ///
    /// As [`DataSequence::to_dict`].
    pub fn to_json(&mut self) -> Result<String> {
        let dict = self.to_dict()?;
        json_dumps_str(&dict)
    }

    /// `from_dict(data)` into this (empty) sequence: every record validated and inserted
    /// with `insert_by_datetime`.
    ///
    /// # Errors
    ///
    /// `TypeError("from_dict() expects a dictionary")`, `ValueError("'records' must be a
    /// list")`, `ValueError("Each record must be a dictionary")`, the validation errors.
    pub fn load_dict(&mut self, data: &Value) -> Result<()> {
        let Value::Dict(dict) = data else {
            return Err(DataError::type_error("from_dict() expects a dictionary"));
        };
        let records = match dict.get(&Value::Str("records".into())) {
            None => return Ok(()),
            Some(Value::List(records)) => records.clone(),
            Some(_) => return Err(DataError::value("'records' must be a list")),
        };
        for item in records {
            if !matches!(item, Value::Dict(_)) {
                return Err(DataError::value("Each record must be a dictionary"));
            }
            let record = self.class.validate(&item)?;
            self.insert_by_datetime(record)?;
        }
        Ok(())
    }

    /// `from_json(text)`: `json.loads` then [`DataSequence::load_dict`].
    ///
    /// # Errors
    ///
    /// `JSONDecodeError`, then as [`DataSequence::load_dict`].
    pub fn load_json(&mut self, text: &str) -> Result<()> {
        let value = pyjson::loads(text).map_err(DataError::from_core)?;
        self.load_dict(&value)
    }

    // ---------------------------------------------------------------- database

    /// `db_save_records()` / `save()`: writes the dirty records and the deletions to the
    /// store; returns how many records it wrote. `0` without a store.
    ///
    /// # Errors
    ///
    /// An error of the store or record serialization. Only committed batches
    /// are cleared, so a retry resumes with the failed batch.
    pub fn db_save_records(&mut self) -> Result<usize> {
        let Some(mut store) = self.store.take() else {
            return Ok(0);
        };
        let result = self.flush_records(store.as_mut());
        self.store = Some(store);
        result
    }

    fn flush_records(&mut self, store: &mut dyn RecordStore) -> Result<usize> {
        let batch = batch_size(store.config().as_ref());
        let mut saved = 0;
        while !self.dirty.is_empty() {
            let mut rows = Vec::new();
            for &ts in self.dirty.iter().take(batch) {
                let record = self
                    .position(ts)
                    .and_then(|pos| self.records.get(pos))
                    .ok_or_else(|| DataError::runtime("Missing dirty record"))?;
                let current = DbTimestamp::from_datetime(&self.require_date_time(record)?)?;
                if current != ts {
                    return Err(DataError::runtime(format!(
                        "Record date_time was mutated after insertion (index key '{ts}' != current '{current}'); use delete_by_datetime()+insert_by_datetime() to re-time a record."
                    )));
                }
                rows.push((ts, self.class.dump(record)?));
            }
            let count = rows.len();
            store.save_records(&self.namespace, rows)?;
            for _ in 0..count {
                if let Some(ts) = self.dirty.pop_first() {
                    self.new.remove(&ts);
                }
            }
            saved += count;
        }
        while !self.deleted.is_empty() {
            let deleted: Vec<_> = self.deleted.iter().take(batch).copied().collect();
            store.delete_records(&self.namespace, &deleted)?;
            saved += deleted.len();
            for ts in deleted {
                self.deleted.remove(&ts);
                self.new.remove(&ts);
            }
        }
        Ok(saved)
    }

    /// `save()`: whether records were written (`False` without a store).
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn save(&mut self) -> Result<bool> {
        Ok(self.db_save_records()? > 0)
    }

    /// `load()`: whether records were loaded (`False` without a store).
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn load(&mut self) -> Result<bool> {
        if self.store.is_none() {
            return Ok(false);
        }
        let before = self.records.len();
        self.loaded = None;
        self.ensure_loaded()?;
        Ok(self.records.len() > before)
    }

    /// `db_keep_duration()` in whole hours (`keep_duration_h`), `None` forever.
    #[must_use]
    pub fn db_keep_hours(&self) -> Option<i64> {
        self.settings.keep_duration_h
    }

    /// `db_vacuum(keep_hours, keep_timestamp)`: deletes the records before the cutoff;
    /// returns how many.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_vacuum(
        &mut self,
        keep_hours: Option<i64>,
        keep_timestamp: Option<Bound>,
    ) -> Result<usize> {
        let keep_hours = match (keep_hours, keep_timestamp) {
            (None, None) => match self.db_keep_hours() {
                None => return Ok(0),
                Some(h) => Some(h),
            },
            (h, _) => h,
        };
        let cutoff = if let Some(hours) = keep_hours {
            let (_, max) = self.db_timestamp_range()?;
            let Some(max) = max else {
                return Ok(0);
            };
            if hours <= 0 {
                Bound::End
            } else {
                let units = eos_time::datetime::Units {
                    hours: eos_time::timedelta::Num::Int(hours - 1),
                    ..eos_time::datetime::Units::default()
                };
                Bound::At(DbTimestamp::from_datetime(
                    &max.to_datetime()?.subtract(&units)?,
                )?)
            }
        } else {
            keep_timestamp.unwrap_or(Bound::Start)
        };
        let deleted = self.delete_range(Bound::Start, cutoff)?;
        self.db_save_records()?;
        Ok(deleted)
    }

    /// `db_count_records()`.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_count_records(&mut self) -> Result<usize> {
        if let Some(store) = self.store.as_mut()
            && self.loaded != Some((Bound::Start, Bound::End))
        {
            let stored = store.count_records(&self.namespace, Bound::Start, Bound::End)?;
            return Ok((stored + self.new.len()).saturating_sub(self.deleted.len()));
        }
        Ok(self.records.len())
    }

    /// `db_get_stats()`: `{"enabled": False}` without a store.
    ///
    /// # Errors
    ///
    /// An error of the store.
    pub fn db_get_stats(&mut self) -> Result<Value> {
        let Some(store) = self.store.as_mut() else {
            return Ok(Value::Dict(Dict::from_str_pairs(vec![(
                "enabled".to_owned(),
                Value::Bool(false),
            )])));
        };
        let total = store.count_records(&self.namespace, Bound::Start, Bound::End)?;
        let opt_int = |v: Option<i64>| v.map_or(Value::None, Value::from);
        let text = |ts: Option<DbTimestamp>| {
            Value::Str(ts.map_or_else(|| "None".to_owned(), |t| t.to_string()))
        };
        let mut stats = Dict::from_str_pairs(vec![
            ("enabled".to_owned(), true.into()),
            ("backend".to_owned(), store.backend_name().into()),
            ("path".to_owned(), store.storage_path().into()),
            (
                "memory_records".to_owned(),
                i64::try_from(self.records.len()).unwrap_or(i64::MAX).into(),
            ),
            ("compression_enabled".to_owned(), store.compression().into()),
            (
                "keep_duration_h".to_owned(),
                opt_int(self.settings.keep_duration_h),
            ),
            (
                "autosave_interval_sec".to_owned(),
                opt_int(self.settings.autosave_interval_sec),
            ),
            (
                "total_records".to_owned(),
                i64::try_from(total).unwrap_or(i64::MAX).into(),
            ),
        ]);
        for (key, value) in store.backend_stats(&self.namespace)? {
            stats.insert(key.into(), value);
        }
        let (min, max) = self.db_timestamp_range()?;
        stats.insert(
            "timestamp_range".into(),
            Value::Dict(Dict::from_str_pairs(vec![
                ("min".to_owned(), text(min)),
                ("max".to_owned(), text(max)),
            ])),
        );
        Ok(Value::Dict(stats))
    }

    fn compact_state(&self, interval_sec: i64) -> Option<DbTimestamp> {
        let key = format!("last_compact_cutoff_{interval_sec}");
        self.metadata
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| parse_db_timestamp(v))
    }

    fn set_compact_state(&mut self, interval_sec: i64, ts: DbTimestamp) -> Result<()> {
        let key = format!("last_compact_cutoff_{interval_sec}");
        let text = ts.to_string();
        if let Some(store) = self.store.as_mut() {
            store.set_metadata(&self.namespace, &key, &text)?;
        }
        match self.metadata.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1.clone_from(&text),
            None => self.metadata.push((key.clone(), text.clone())),
        }
        Ok(())
    }

    /// `db_compact(compact_tiers)`: every tier, the coarsest first; returns the number of
    /// records deleted.
    ///
    /// # Errors
    ///
    /// The errors of the store, of `to_duration` and of the record class.
    pub fn db_compact(&mut self, compact_tiers: Option<&[(Duration, Duration)]>) -> Result<usize> {
        let tiers: Vec<(Duration, Duration)> =
            compact_tiers.map_or_else(|| self.compact_tiers.clone(), <[_]>::to_vec);
        let mut total = 0;
        for (age, interval) in tiers.iter().rev() {
            total += self.compact_tier(age, interval)?;
        }
        Ok(total)
    }

    #[allow(clippy::too_many_lines)]
    fn compact_tier(
        &mut self,
        age_threshold: &Duration,
        target_interval: &Duration,
    ) -> Result<usize> {
        let interval_sec = crate::timestamp::int_of_seconds(target_interval.total_seconds())?;
        if interval_sec <= 0 {
            return Ok(0);
        }
        let (min, max) = self.db_timestamp_range()?;
        let Some(max) = max else {
            return Ok(0);
        };
        let newest = max.to_datetime()?;
        let raw_cutoff = newest.minus_duration(age_threshold)?;
        let raw_cutoff_epoch = crate::timestamp::int_of_seconds(raw_cutoff.timestamp()?)?;
        let cutoff_epoch = floor_div(raw_cutoff_epoch, interval_sec) * interval_sec;
        let new_cutoff = DbTimestamp(cutoff_epoch);
        let mut previous = self.compact_state(interval_sec);
        if previous.is_none()
            && let Some(store) = self.store.as_mut()
        {
            let key = format!("last_compact_cutoff_{interval_sec}");
            previous = store
                .metadata(&self.namespace, &key)?
                .as_deref()
                .and_then(parse_db_timestamp);
        }
        if previous.is_some_and(|last| last >= new_cutoff) {
            return Ok(0);
        }
        let Some(min) = min else {
            return Ok(0);
        };
        let raw_start = previous.unwrap_or(min);
        if raw_start >= new_cutoff {
            return Ok(0);
        }
        let window_start = DbTimestamp(floor_div(raw_start.0, interval_sec) * interval_sec);
        let window_end = new_cutoff;
        self.ensure_range(Bound::At(window_start), Bound::At(window_end))?;
        let existing = match self.store.as_mut() {
            Some(store) => store.count_records(
                &self.namespace,
                Bound::At(window_start),
                Bound::At(window_end),
            )?,
            None => 0,
        };
        let window_sec = window_end.0 - window_start.0;
        let resampled_count =
            usize::try_from((window_sec + interval_sec - 1) / interval_sec).unwrap_or(usize::MAX);
        if existing == 0 {
            self.set_compact_state(interval_sec, new_cutoff)?;
            return Ok(0);
        }
        let (ws_us, we_us) = (window_start.instant(), window_end.instant());
        if existing <= resampled_count {
            let mut in_window: Vec<(i64, usize)> = Vec::new();
            for (pos, record) in self.records.iter().enumerate() {
                let us = instant_us(&self.require_date_time(record)?)?;
                if ws_us <= us && us < we_us {
                    in_window.push((us, pos));
                }
            }
            let mut misaligned = false;
            for (_, pos) in &in_window {
                if let Some(record) = self.records.get(*pos) {
                    let dt = self.require_date_time(record)?;
                    let epoch = crate::timestamp::int_of_seconds(dt.timestamp()?)?;
                    if epoch - floor_div(epoch, interval_sec) * interval_sec != 0 {
                        misaligned = true;
                    }
                }
            }
            if !misaligned {
                self.set_compact_state(interval_sec, new_cutoff)?;
                return Ok(0);
            }
            in_window.sort_by_key(|(us, _)| *us);
            let mut buckets: BTreeMap<i64, Vec<(String, Value)>> = BTreeMap::new();
            let writable = self.record_keys_writable();
            for (_, pos) in &in_window {
                let Some(record) = self.records.get(*pos) else {
                    continue;
                };
                let dt = self.require_date_time(record)?;
                let epoch = crate::timestamp::int_of_seconds(dt.timestamp()?)?;
                let snapped = floor_div(epoch, interval_sec) * interval_sec;
                let bucket = buckets.entry(snapped).or_default();
                for key in &writable {
                    if key == DATE_TIME {
                        continue;
                    }
                    let Ok(value) = self.class.get(record, key) else {
                        continue;
                    };
                    if !matches!(value, Value::None) && !bucket.iter().any(|(k, _)| k == key) {
                        bucket.push((key.clone(), value));
                    }
                }
            }
            let deleted = self.delete_range(Bound::At(window_start), Bound::At(window_end))?;
            for (epoch, values) in buckets {
                if values.is_empty() {
                    continue;
                }
                let mut data = vec![(
                    DATE_TIME.to_owned(),
                    from_datetime(DbTimestamp(epoch).to_datetime()?),
                )];
                data.extend(values);
                let record = self.class.create(data)?;
                self.insert_new(record, true)?;
            }
            self.db_save_records()?;
            self.set_compact_state(interval_sec, new_cutoff)?;
            return Ok(deleted);
        }
        let mut compacted: Vec<(String, Column)> = Vec::new();
        let mut stamps: Vec<i64> = Vec::new();
        let start_dt = window_start.to_datetime()?;
        let end_dt = window_end.to_datetime()?;
        for key in self.record_keys_writable() {
            if key == DATE_TIME {
                continue;
            }
            let query = SeriesQuery {
                start: Some(start_dt.clone()),
                end: Some(end_dt.clone()),
                interval: Some(target_interval.clone()),
                fill_method: Some("time".to_owned()),
                boundary: "context".to_owned(),
                align_to_interval: true,
                ..SeriesQuery::default()
            };
            let array = match self.key_to_array(&key, &query) {
                Ok(a) => a,
                Err(e) if e.is_key_error() || e.is_type_error() || e.is_value_error() => continue,
                Err(e) => return Err(e),
            };
            if array.is_empty() {
                continue;
            }
            if stamps.is_empty() {
                let first = window_start.0;
                stamps = (0..i64::try_from(array.len()).unwrap_or(0))
                    .map(|i| first + i * interval_sec)
                    .collect();
            }
            if array.len() == stamps.len() {
                compacted.push((key, array));
            }
        }
        if compacted.is_empty() || stamps.is_empty() {
            self.set_compact_state(interval_sec, new_cutoff)?;
            return Ok(0);
        }
        let deleted = self.delete_range(Bound::At(window_start), Bound::At(window_end))?;
        for (i, epoch) in stamps.iter().enumerate() {
            let values: Vec<(String, Value)> = compacted
                .iter()
                .filter_map(|(k, column)| match column.get(i) {
                    Some(Value::None) | None => None,
                    Some(v) => Some((k.clone(), v)),
                })
                .collect();
            if values.is_empty() {
                continue;
            }
            let mut data = vec![(
                DATE_TIME.to_owned(),
                from_datetime(DbTimestamp(*epoch).to_datetime()?),
            )];
            data.extend(values);
            let record = self.class.create(data)?;
            self.insert_new(record, true)?;
        }
        self.db_save_records()?;
        self.set_compact_state(interval_sec, new_cutoff)?;
        Ok(deleted)
    }
}

/// A `DatabaseTimestamp` text back to the timestamp.
pub(crate) fn parse_db_timestamp(text: &str) -> Option<DbTimestamp> {
    let b = text.as_bytes();
    if b.len() != 16 || b.get(8) != Some(&b'T') || b.get(15) != Some(&b'Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { text.get(r)?.parse().ok() };
    let n = eos_time::datetime::Naive::new(
        num(0..4)?,
        num(4..6)?,
        num(6..8)?,
        num(9..11)?,
        num(11..13)?,
        num(13..15)?,
        0,
    )
    .ok()?;
    let days = n.ordinal() - 719_163;
    Some(DbTimestamp(
        days * 86_400 + i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second),
    ))
}

/// `str(list_of_str)`: `['a', 'b']`.
#[must_use]
pub fn py_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| eos_time::pystr::repr(s)).collect();
    format!("[{}]", parts.join(", "))
}

/// `json.dumps(value, default=str)`.
///
/// # Errors
///
/// The `ValueError` of a circular value, the exception of a `str`.
pub fn json_dumps_str(value: &Value) -> Result<String> {
    let options = DumpsOptions {
        default: JsonDefault::Str,
        ..DumpsOptions::default()
    };
    pyjson::dumps(value, &options).map_err(DataError::from_core)
}
