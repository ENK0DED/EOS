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
//! on demand. Startup warms a bounded window. Explicit queries cover their full range.

use std::collections::{BTreeMap, BTreeSet};

use eos_coremodel::pyjson::{self, DumpsOptions, JsonDefault};
use eos_database::database::DatabaseEnv;
use eos_log::Level;
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use eos_time::duration::Duration;
use eos_time::tz::TzArg;

use crate::error::{DataError, Result};
use crate::record::{DATE_TIME, DataRecord, RecordClass};
use crate::resample;
use crate::series::{Column, Numeric, Series};
use crate::store::{MAX_RANGE_BYTES, RecordStore, batch_size, range_too_large};
use crate::timestamp::{
    Bound, DbTimestamp, TimeWindow, datetime_utc, floor_div, instant_us, iso_string, now,
    search_window, to_local,
};

const US_PER_SECOND: i64 = 1_000_000;
/// The module of the reference that logs the operations on a store.
const MODULE: &str = "core.databaseabc";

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

/// Maximum number of clean rows kept per database sequence.
pub const CACHE_ROWS: usize = 4096;
/// Budget for the serialized and expanded values in each sequence's clean window.
pub const CACHE_BYTES: usize = 8 << 20;
const DEFAULT_INITIAL_HOURS: i64 = 48;
/// Unreadable records remembered, so that the log has each of them once.
const UNREADABLE_NOTES: usize = 1000;

/// The records one scan could not read: the key and the exception class. A damaged database
/// can hold any number of them, so only the first [`UNREADABLE_NOTES`] are kept, the others
/// are counted.
#[derive(Default)]
struct Unreadable {
    rows: Vec<(DbTimestamp, String)>,
    more: usize,
}

impl Unreadable {
    fn push(&mut self, ts: DbTimestamp, class: String) {
        if self.rows.len() < UNREADABLE_NOTES {
            self.rows.push((ts, class));
        } else {
            self.more += 1;
        }
    }
}

// Writes and memory stores lack the decoder's cost. Charge the dumped values
// recursively, including configured data, lists, and measurement quality.
pub(crate) fn value_bytes(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::Str(s) => s.len(),
            Value::Bytes(b) => b.len(),
            Value::Dict(d) => d.iter().map(|(k, v)| value_bytes(k) + value_bytes(v)).sum(),
            Value::List(items) | Value::Tuple(items) => items.iter().map(value_bytes).sum(),
            _ => 0,
        }
}

fn charge(remaining: &mut usize, bytes: usize) -> Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or_else(range_too_large)?;
    Ok(())
}

/// The records of a sequence that were changed since the last save.
pub(crate) struct Changes {
    revision: u64,
    pub(crate) records: Vec<(DbTimestamp, Value)>,
    pub(crate) deleted: Vec<DbTimestamp>,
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
    // Counts the changes, so that a save on another thread knows whether more followed.
    revision: u64,
    // The revision of the last save.
    saved: u64,
    store: Option<Box<dyn RecordStore>>,
    // Most recent complete database window, including confirmed empty space.
    loaded: Option<(Bound, Bound)>,
    // Conservative until the window is evicted. Dirty rows are always pinned.
    clean_bytes: usize,
    // Out-of-order writes append to an indexed tail. Merge it before ordered reads.
    pending: BTreeMap<DbTimestamp, usize>,
    metadata: Vec<(String, String)>,
    // Stored records that cannot be read and are in the log.
    unreadable: BTreeSet<DbTimestamp>,
    /// Measurements: text in a series or an import is a number or no value.
    pub(crate) text_is_no_value: bool,
    /// The topics of `Measurement._reported_warnings`, see [`Self::warn_once`].
    pub(crate) warnings: BTreeSet<String>,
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
            revision: 0,
            saved: 0,
            store: None,
            loaded: None,
            clean_bytes: 0,
            pending: BTreeMap::new(),
            metadata: Vec::new(),
            unreadable: BTreeSet::new(),
            text_is_no_value: false,
            warnings: BTreeSet::new(),
            settings: SequenceSettings::default(),
            compact_tiers: default_compact_tiers().unwrap_or_default(),
        }
    }

    /// The sequence over a store (`db_enabled`); the records load at the first access.
    #[must_use]
    pub fn with_store(mut self, store: Box<dyn RecordStore>) -> Self {
        if let Some(config) = store.config() {
            self.settings.keep_duration_h = config.keep_duration_h;
            self.settings.autosave_interval_sec = config.autosave_interval_sec;
        }
        self.store = Some(store);
        self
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

    /// All logical records in order, as a borrowed slice. For larger database
    /// histories use [`Self::visit_records`] or [`Self::collect_records`].
    ///
    /// # Errors
    /// Store errors, or a full history that cannot fit in the clean cache.
    pub fn records(&mut self) -> Result<&[DataRecord]> {
        self.order_records();
        if self.db_enabled() && self.loaded != Some((Bound::Start, Bound::End)) {
            let mut rows = self.records.len() - self.dirty.len();
            let mut remaining = CACHE_BYTES.saturating_sub(self.clean_bytes);
            self.scan(Bound::Start, Bound::End, false, |_, _, cost| {
                if cost != 0 {
                    rows += 1;
                    if rows > CACHE_ROWS {
                        return Err(range_too_large());
                    }
                    charge(&mut remaining, cost)?;
                }
                Ok(true)
            })?;
            if self.loaded != Some((Bound::Start, Bound::End)) {
                return Err(range_too_large());
            }
            self.order_records();
        }
        Ok(&self.records)
    }

    /// Materialize an owned, complete snapshot without pinning it in the cache.
    ///
    /// # Errors
    /// Store errors or a result above the materialization budget.
    pub fn collect_records(&mut self) -> Result<Vec<DataRecord>> {
        let mut records = Vec::new();
        let class = self.class.clone();
        let mut remaining = MAX_RANGE_BYTES;
        self.scan(Bound::Start, Bound::End, false, |_, row, cost| {
            let cost = if cost == 0 {
                value_bytes(&class.dump(row)?)
            } else {
                cost
            };
            charge(&mut remaining, cost)?;
            records.push(row.clone());
            Ok(true)
        })?;
        Ok(records)
    }

    // ---------------------------------------------------------------- store

    /// `_db_record_from_item`: the stored record, its time made to match its key. A local
    /// time of a former version comes back one hour early in the repeated hour of a
    /// clock change.
    fn read_stored(&self, ts: DbTimestamp, dump: &Value) -> Result<DataRecord> {
        let mut record = self.class.validate(dump)?;
        let date_time = self.require_date_time(&record)?;
        if DbTimestamp::from_datetime(&date_time)? != ts {
            let exact = datetime_utc(ts.instant() + i64::from(date_time.n.microsecond))?;
            self.class
                .set(&mut record, DATE_TIME, from_datetime(to_local(&exact)?))?;
        }
        Ok(record)
    }

    /// Log the stored records that could not be read, each once. They are skipped and stay in
    /// the database.
    fn note_unreadable(&mut self, found: Unreadable) {
        let mut new = 0;
        let mut shown = Vec::new();
        for (ts, class) in found.rows {
            if self.unreadable.len() < UNREADABLE_NOTES && self.unreadable.insert(ts) {
                new += 1;
                if shown.len() < 5 {
                    shown.push(format!("b'{ts}' ({class})"));
                }
            }
        }
        if new == 0 {
            return;
        }
        let count = new + found.more;
        eos_log::error!(
            MODULE,
            "Skipped {count} unreadable records of database '{}', they stay in the database: {}{}",
            self.namespace,
            shown.join(", "),
            if count > shown.len() { ", ..." } else { "" }
        );
    }

    fn evict_clean(&mut self) {
        self.loaded = None;
        self.clean_bytes = 0;
        self.order_records();
        let mut timestamps = self.timestamps.iter();
        self.records
            .retain(|_| timestamps.next().is_some_and(|ts| self.dirty.contains(ts)));
        self.timestamps.retain(|ts| self.dirty.contains(ts));
        self.records.shrink_to(CACHE_ROWS);
        self.timestamps.shrink_to(CACHE_ROWS);
    }

    /// Visit every visible record in `[start, end)` in UTC order, including
    /// pending edits. A visitor may see a prefix before a later page fails.
    ///
    /// # Errors
    /// The first store, validation or visitor error. Failed reads do not
    /// publish partially loaded windows.
    pub fn visit_records(
        &mut self,
        start: Bound,
        end: Bound,
        mut visit: impl FnMut(&DataRecord) -> Result<()>,
    ) -> Result<()> {
        self.scan(start, end, false, |_, record, _| {
            visit(record)?;
            Ok(true)
        })
    }

    // Merge the ordered resident index with a paginated scan. A resident
    // edit wins ties, including changes to just one channel of a stored row.
    // Stage at most one clean window and publish only on success.
    pub(crate) fn scan(
        &mut self,
        start: Bound,
        end: Bound,
        reverse: bool,
        mut visit: impl FnMut(DbTimestamp, &DataRecord, usize) -> Result<bool>,
    ) -> Result<()> {
        if start >= end {
            return Ok(());
        }
        self.order_records();
        let lo = self.timestamps.partition_point(|ts| Bound::At(*ts) < start);
        let hi = self.timestamps.partition_point(|ts| Bound::At(*ts) < end);
        let mut range = lo..hi;
        let mut memory = std::iter::from_fn(|| {
            if reverse {
                range.next_back()
            } else {
                range.next()
            }
        })
        .peekable();
        if self.store.is_none() || self.loaded.is_some_and(|(a, b)| a <= start && end <= b) {
            for i in memory {
                if !visit(self.timestamps[i], &self.records[i], 0)? {
                    break;
                }
            }
            return Ok(());
        }
        let Some(mut store) = self.store.take() else {
            return Ok(());
        };
        let mut staged = Vec::new();
        let mut unreadable = Unreadable::default();
        let mut bytes = 0usize;
        let mut complete = true;
        let mut more = true;
        let result = store.scan(
            &self.namespace,
            start,
            end,
            reverse,
            &mut |ts, dump, cost| {
                while let Some(&i) = memory.peek() {
                    let t = self.timestamps[i];
                    if (reverse && t < ts) || (!reverse && t > ts) {
                        break;
                    }
                    memory.next();
                    more = visit(t, &self.records[i], 0)?;
                    if !more || t == ts {
                        return Ok(more);
                    }
                }
                if self.deleted.contains(&ts) {
                    return Ok(true);
                }
                let cost = match &dump {
                    Ok(dump) if cost == 0 => value_bytes(dump),
                    _ => cost,
                };
                let record = match dump.and_then(|dump| self.read_stored(ts, &dump)) {
                    Ok(record) => record,
                    Err(error) => {
                        unreadable.push(ts, error.class);
                        return Ok(true);
                    }
                };
                more = visit(ts, &record, cost)?;
                if staged.len() >= CACHE_ROWS || bytes.saturating_add(cost) > CACHE_BYTES {
                    if !more {
                        return Ok(false);
                    }
                    staged.clear();
                    bytes = 0;
                    complete = false;
                }
                if cost <= CACHE_BYTES {
                    staged.push((ts, record));
                    bytes += cost;
                }
                Ok(more)
            },
        );
        self.store = Some(store);
        self.note_unreadable(unreadable);
        result?;
        if more {
            for i in memory {
                if !visit(self.timestamps[i], &self.records[i], 0)? {
                    break;
                }
            }
        }
        if self.clean_bytes.saturating_add(bytes) > CACHE_BYTES
            || self.records.len() - self.dirty.len() + staged.len() > CACHE_ROWS
        {
            self.evict_clean();
            complete = false;
        }
        self.clean_bytes += bytes;
        for (ts, record) in staged {
            self.append(ts, record);
        }
        if more && complete {
            self.loaded = Some(match self.loaded {
                Some((lo, hi)) if lo <= end && start <= hi => (lo.min(start), hi.max(end)),
                _ => (start, end),
            });
        }
        Ok(())
    }

    fn fetch_point(&mut self, ts: DbTimestamp) -> Result<()> {
        if self.position(ts).is_some() || self.deleted.contains(&ts) || self.store.is_none() {
            return Ok(());
        }
        let end = Bound::At(ts.after());
        if self
            .loaded
            .is_some_and(|(lo, hi)| lo <= Bound::At(ts) && end <= hi)
        {
            return Ok(());
        }
        let mut found = None;
        if let Some(store) = self.store.as_mut() {
            store.scan(
                &self.namespace,
                Bound::At(ts),
                end,
                false,
                &mut |_, dump, cost| {
                    found = Some((dump, cost));
                    Ok(false)
                },
            )?;
        }
        if let Some((dump, cost)) = found {
            let cost = match &dump {
                Ok(dump) if cost == 0 => value_bytes(dump),
                _ => cost,
            };
            let record = match dump.and_then(|dump| self.read_stored(ts, &dump)) {
                Ok(record) => record,
                Err(error) => {
                    let mut unreadable = Unreadable::default();
                    unreadable.push(ts, error.class);
                    self.note_unreadable(unreadable);
                    return Ok(());
                }
            };
            // A single oversized borrowed record may occupy the cache alone.
            if self.clean_bytes.saturating_add(cost) > CACHE_BYTES
                || self.records.len() - self.dirty.len() >= CACHE_ROWS
            {
                self.evict_clean();
            }
            self.append(ts, record);
            self.clean_bytes += cost;
        }
        Ok(())
    }

    /// Whether the store holds a record at `ts` that cannot be read.
    fn is_unreadable(&mut self, ts: DbTimestamp) -> Result<bool> {
        if self.position(ts).is_some() {
            return Ok(false);
        }
        let Some(mut store) = self.store.take() else {
            return Ok(false);
        };
        let mut unreadable = false;
        let (start, end) = (Bound::At(ts), Bound::At(ts.after()));
        let result = store.scan(&self.namespace, start, end, false, &mut |ts, dump, _| {
            unreadable = dump.and_then(|dump| self.read_stored(ts, &dump)).is_err();
            Ok(false)
        });
        self.store = Some(store);
        result?;
        Ok(unreadable)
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
    /// `KeyError("Key '<key>' is not in writable record keys: [...]")`; another text for
    /// `date_time`, the index of the records.
    pub fn validate_key_writable(&self, key: &str) -> Result<()> {
        if key == DATE_TIME {
            return Err(DataError::key(
                "Key 'date_time' is the index of the records, not a writable value",
            ));
        }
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

    /// `db_get_record(target, time_window=..., record_filter=...)`: the position of the
    /// record at or nearest to `target`.
    fn find(
        &mut self,
        target: DbTimestamp,
        window: &TimeWindow,
        filter: &dyn Fn(&RecordClass, &DataRecord) -> bool,
    ) -> Result<Option<usize>> {
        let width = match window {
            TimeWindow::Width(width) => Some(normalize_duration(width)?),
            _ => None,
        };
        let bounds = width
            .as_ref()
            .map(|w| search_window(target, w))
            .transpose()?;
        self.fetch_point(target)?;
        if let Some(pos) = self.position(target)
            && filter(&self.class, &self.records[pos])
        {
            return Ok(Some(pos));
        }
        if matches!(window, TimeWindow::Exact) {
            return Ok(None);
        }
        let class = self.class.clone();
        let mut best: Option<(DbTimestamp, f64)> = None;
        let mut consider = |ts: DbTimestamp, row: &DataRecord, _: usize| {
            if filter(&class, row)
                && let Some(dt) = row.date_time()
            {
                let distance = ((instant_us(dt)? - target.instant()) as f64 / 1e6).abs();
                // A tie goes to the later second.
                if best.is_none_or(|(t, d)| distance < d || (distance == d && ts > t)) {
                    best = Some((ts, distance));
                }
                return Ok(false);
            }
            Ok(true)
        };
        let (start, end) = bounds.map_or((Bound::Start, Bound::End), |(s, e)| {
            (Bound::At(s), Bound::At(e.after()))
        });
        self.scan(Bound::At(target.after()), end, false, &mut consider)?;
        self.scan(start, Bound::At(target), true, &mut consider)?;
        let Some((ts, distance)) = best else {
            return Ok(None);
        };
        if width.is_some_and(|w| distance > w.total_seconds() / 2.0) {
            return Ok(None);
        }
        self.fetch_point(ts)?;
        Ok(self.position(ts))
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
            self.revision += 1;
            self.dirty.insert(ts);
            if !restored {
                self.new.insert(ts);
            }
        }
        Ok(())
    }

    /// Record edits and deletions still awaiting persistence.
    pub fn pending_writes(&self) -> usize {
        self.dirty.len() + self.deleted.len()
    }

    pub(crate) fn snapshot_saved(&mut self) {
        if self.store.is_none() {
            self.saved = self.revision;
            self.dirty.clear();
            self.new.clear();
            self.deleted.clear();
        }
    }

    pub(crate) fn is_saved(&self) -> bool {
        self.revision == self.saved
    }

    /// Whether nothing was changed or deleted since `changes`.
    pub(crate) fn is_current(&self, changes: &Changes) -> bool {
        self.revision == changes.revision
    }

    /// The changes since the last save, see [`crate::measurement::Unsaved`].
    pub(crate) fn changes(&mut self) -> Result<Changes> {
        self.order_records();
        let records = self
            .dirty
            .iter()
            .map(|&ts| {
                let record = self
                    .position(ts)
                    .and_then(|pos| self.records.get(pos))
                    .ok_or_else(|| DataError::runtime("Missing dirty record"))?;
                Ok((ts, self.class.dump(record)?))
            })
            .collect::<Result<_>>()?;
        Ok(Changes {
            revision: self.revision,
            records,
            deleted: self.deleted.iter().copied().collect(),
        })
    }

    /// The timestamps of the records in memory, in order: all of them without a store.
    pub(crate) fn timestamps(&mut self) -> &[DbTimestamp] {
        self.order_records();
        &self.timestamps
    }

    pub(crate) fn database(&self) -> Option<DatabaseEnv> {
        self.store.as_ref().and_then(|store| store.database())
    }

    /// Notes that another thread has written `changes`, unless more followed: a later save
    /// then writes them once more.
    pub(crate) fn changes_saved(&mut self, changes: &Changes) {
        if !self.is_current(changes) {
            return;
        }
        for (ts, record) in &changes.records {
            self.clean_bytes = self.clean_bytes.saturating_add(value_bytes(record));
            self.unreadable.remove(ts);
        }
        self.saved = self.revision;
        self.dirty.clear();
        self.new.clear();
        self.deleted.clear();
    }

    fn mark_dirty(&mut self, pos: usize) {
        if let Some(ts) = self.timestamps.get(pos) {
            self.revision += 1;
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
        if let Some(ts) = self.stored_edge(Bound::Start, Bound::End, false)? {
            min = Some(min.map_or(ts, |m| m.min(ts)));
        }
        if let Some(ts) = self.stored_edge(Bound::Start, Bound::End, true)? {
            max = Some(max.map_or(ts, |m| m.max(ts)));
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
        if self.deleted.is_empty() {
            return store.edge(&self.namespace, start, end, reverse);
        }
        while start < end {
            let keys = store.timestamp_page(&self.namespace, start, end, reverse, 128)?;
            let Some(&last) = keys.last() else { break };
            if let Some(ts) = keys.into_iter().find(|ts| !self.deleted.contains(ts)) {
                return Ok(Some(ts));
            }
            if reverse {
                end = Bound::At(last);
            } else {
                start = Bound::At(last.after());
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
    /// record in its second ([`RecordClass::merge`]).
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
                if let Some(existing) = self.records.get_mut(pos) {
                    self.class.merge(existing, &record)?;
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
    /// `KeyError` for a key that is not writable; the validation errors of the fields.
    pub fn update_value(&mut self, date: &DateTime, values: Vec<(String, Value)>) -> Result<()> {
        for (key, _) in &values {
            self.validate_key_writable(key)?;
        }
        let ts = DbTimestamp::from_datetime(date)?;
        match self.find(ts, &TimeWindow::Exact, &|_, _| true)? {
            None => {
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
    pub(crate) fn multiple_values(&self, key: &str) -> DataError {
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
                let data = vec![
                    (DATE_TIME.to_owned(), from_datetime(date.clone())),
                    (key.to_owned(), value),
                ];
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
        let mut items = series.items();
        if self.text_is_no_value && items.iter().any(|(_, v)| v.as_str_like().is_some()) {
            // Text entries that are no number are left out, None is kept as NaN.
            let mut lists = vec![(
                key.to_owned(),
                items.iter().map(|(_, value)| value.clone()).collect(),
            )];
            self.convert_text(&mut lists)?;
            let numbers = lists.pop().map(|(_, values)| values).unwrap_or_default();
            items = items
                .into_iter()
                .zip(numbers)
                .filter(|((_, value), number)| {
                    !matches!(number, Value::None) || matches!(value, Value::None)
                })
                .map(|((us, _), number)| Ok((us, float_or_nan(&number)?)))
                .collect::<Result<_>>()?;
        }
        self.validate_key_writable(key)?;
        for (us, value) in items {
            let date = to_local(&datetime_utc(us)?)?;
            self.upsert_key(&date, key, value)?;
        }
        Ok(())
    }

    /// `Measurement._convert_text`: numbers sent as text become numbers, other text becomes
    /// `None`, so the other values are kept.
    ///
    /// # Errors
    ///
    /// `ValueError` if there is text and not a single usable value.
    pub(crate) fn convert_text(&mut self, lists: &mut [(String, Vec<Value>)]) -> Result<()> {
        let mut ignored = Dict::new();
        for (key, values) in lists.iter_mut() {
            let mut first: Option<String> = None;
            for value in values {
                let Some(text) = value.as_str_like() else {
                    continue;
                };
                *value = match eos_time::pystr::float(text) {
                    Ok(number) if number.is_finite() => Value::Float(number),
                    _ => {
                        if first.as_deref().is_none_or(|known| text < known) {
                            first = Some(text.to_owned());
                        }
                        Value::None
                    }
                };
            }
            if let Some(text) = first {
                let text: String = text.chars().take(50).collect();
                ignored.insert(Value::from(key.as_str()), Value::Str(text));
            }
        }
        if !ignored.is_empty() && lists.iter().all(|(_, values)| values.iter().all(is_na)) {
            return Err(DataError::value(format!(
                "No usable measurement value, text is no number: {}",
                Value::Dict(ignored).repr()
            )));
        }
        for (key, _) in lists.iter() {
            let topic = format!("text-value:{key}");
            if let Some(text) = ignored.get_str(key) {
                let message = format_args!("Measurement '{key}': ignored text {}.", text.repr());
                self.warn_once(Level::Warning, vec![topic], message);
            } else {
                self.warnings.remove(&topic);
            }
        }
        Ok(())
    }

    /// `Measurement._warn_once`: log a lasting condition once at `level`, then as debug until
    /// its topic is removed from the warnings. Several topics log at `level` if any of them
    /// is new. Returns whether it was new.
    pub(crate) fn warn_once(
        &mut self,
        level: Level,
        topics: Vec<String>,
        message: std::fmt::Arguments<'_>,
    ) -> bool {
        let known = self.warnings.len();
        self.warnings.extend(topics);
        let new = self.warnings.len() > known;
        let level = if new { level } else { Level::Debug };
        eos_log::log(level, "measurement.measurement", message);
        new
    }

    // ---------------------------------------------------------------- key access

    fn bound_ts(dt: Option<&DateTime>) -> Result<Option<DbTimestamp>> {
        dt.map(DbTimestamp::from_datetime).transpose()
    }

    fn value_of(class: &RecordClass, record: &DataRecord, key: &str) -> Result<Value> {
        match class.get(record, key) {
            Ok(v) => Ok(v),
            Err(e) if e.class == "AttributeError" => Ok(Value::None),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn visit_key(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
        mut visit: impl FnMut(&DateTime, Value) -> Result<()>,
    ) -> Result<()> {
        self.validate_key(key)?;
        let start = Self::bound_ts(start)?.map_or(Bound::Start, Bound::At);
        let end = Self::bound_ts(end)?.map_or(Bound::End, Bound::At);
        let class = self.class.clone();
        self.visit_records(start, end, |record| {
            if let Some(dt) = record.date_time() {
                let value = Self::value_of(&class, record, key)?;
                if !dropna || !is_na(&value) {
                    visit(dt, value)?;
                }
            }
            Ok(())
        })
    }

    /// `visit_key` for `key_to_raw_series`, which `PVForecastProvider` overrides: without
    /// `dropna`, a record that holds a measured value but no forecast is no forecast slot.
    pub(crate) fn visit_slots(
        &mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        dropna: bool,
        mut visit: impl FnMut(&DateTime, Value) -> Result<()>,
    ) -> Result<()> {
        let mut measured = BTreeSet::new();
        if let Some((beside, forecast)) = self.class.measured
            && !dropna
            && forecast.contains(&key)
        {
            self.visit_key(beside, start, end, true, |dt, _| {
                measured.insert(instant_us(dt)?);
                Ok(())
            })?;
        }
        self.visit_key(key, start, end, dropna, |dt, value| {
            if is_na(&value) && measured.contains(&instant_us(dt)?) {
                return Ok(());
            }
            visit(dt, value)
        })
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
        let mut out = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.visit_key(key, start, end, dropna, |dt, value| {
            charge(&mut remaining, size_of::<DateTime>() + value_bytes(&value))?;
            out.push((iso_string(dt)?, value));
            Ok(())
        })?;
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
            Some(record) => Self::value_of(&self.class, record, key)?,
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
        let mut dates = Vec::new();
        let mut values = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.visit_key(key, start, end, dropna, |dt, value| {
            charge(&mut remaining, size_of::<DateTime>() + value_bytes(&value))?;
            dates.push(dt.clone());
            values.push(value);
            Ok(())
        })?;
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
        let mut index = Vec::new();
        let mut values = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.visit_slots(key, start.as_ref(), end.as_ref(), dropna, |dt, value| {
            charge(&mut remaining, size_of::<DateTime>() + value_bytes(&value))?;
            index.push(instant_us(dt)?);
            values.push(value);
            Ok(())
        })?;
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
        let series = self.resampled_series(key, query)?;
        // The caller renders the text of every slot.
        resample::check_text_bytes(series.values.text_bytes())?;
        Ok(series)
    }

    /// [`DataSequence::key_to_series`] without the limit of its text, which the slots share.
    fn resampled_series(&mut self, key: &str, query: &SeriesQuery) -> Result<Series> {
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
        // The window and its context are read on their own: the records between them hold no
        // value for this key.
        let mut query_start = start.clone();
        let mut query_end = end.clone();
        let mut ranges = vec![(start.clone(), end.clone())];
        if query.boundary == "context" {
            if let Some(qs) = &start {
                let ts = DbTimestamp::from_datetime(qs)?;
                if let Some(prev) = self.neighbour_with_value(key, ts, true, query.dropna)? {
                    let previous = prev.to_datetime()?;
                    ranges.insert(0, (Some(previous.clone()), Some(next_second(&previous)?)));
                    query_start = Some(previous);
                }
            }
            if let Some(e) = &end {
                let ts = DbTimestamp::from_datetime(e)?;
                let after = next_second(e)?;
                if let Some(window) = ranges.last_mut() {
                    window.1 = Some(after.clone());
                }
                query_end = Some(after);
                if let Some(next) = self.neighbour_with_value(key, ts, false, query.dropna)? {
                    let next = next.to_datetime()?;
                    let after = next_second(&next)?;
                    ranges.push((Some(next), Some(after.clone())));
                    query_end = Some(after);
                }
            }
        }
        if let (Some(s), Some(e)) = (&start, &end)
            && instant_us(s)? > instant_us(e)?
        {
            // Reversed bounds: the sample after the end may precede the one before the start.
            // pandas sorts them, and the truncated result is empty.
            ranges.sort_by_cached_key(|(from, _)| from.as_ref().and_then(|dt| instant_us(dt).ok()));
        }
        let request = Resampling {
            key,
            query,
            interval: &interval,
            freq,
            start: start.as_ref(),
            end: end.as_ref(),
            query_start: query_start.as_ref(),
            query_end: query_end.as_ref(),
            ranges: &ranges,
        };
        // A value that is no number makes the series categorical.
        let resampled = match self.resample(&request, false)? {
            Some(resampled) => resampled,
            None => self
                .resample(&request, true)?
                .ok_or_else(|| DataError::runtime("Missing resampling origin"))?,
        };
        let (mut out_index, mut out_values) = (resampled.index, resampled.values);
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

    /// The nearest record before or after `ts` that holds a value for the key; any record
    /// without `dropna`.
    fn neighbour_with_value(
        &mut self,
        key: &str,
        ts: DbTimestamp,
        before: bool,
        dropna: bool,
    ) -> Result<Option<DbTimestamp>> {
        if !dropna {
            return if before {
                self.db_previous_timestamp(ts)
            } else {
                self.db_next_timestamp(ts)
            };
        }
        let (start, end) = if before {
            (Bound::Start, Bound::At(ts))
        } else {
            (Bound::At(ts.after()), Bound::End)
        };
        let class = self.class.clone();
        let mut found = None;
        self.scan(start, end, before, |ts, record, _| {
            if !is_na(&Self::value_of(&class, record, key)?) {
                found = Some(ts);
            }
            Ok(found.is_none())
        })?;
        Ok(found)
    }

    /// Aggregates and fills the samples of a query: numbers, or categories. `None` if a
    /// value is no number.
    fn resample(
        &mut self,
        request: &Resampling<'_>,
        categories: bool,
    ) -> Result<Option<resample::Resampled>> {
        let mut bins: Option<Bins> = None;
        let mut last = None;
        let mut numeric = true;
        let mut push = |time: i64, value: Value, dummy: bool| -> Result<()> {
            if !categories
                && !is_na(&value)
                && matches!(crate::series::numeric_of(&value), Numeric::Nan)
            {
                numeric = false;
            }
            if !numeric {
                return Ok(());
            }
            let mut first = None;
            let bins = match &mut bins {
                Some(bins) => bins,
                None => {
                    // The lower bound is rounded down to a whole second. At most one real
                    // sample can precede the requested fractional instant.
                    first = match request.query_start {
                        Some(qs) if time >= instant_us(qs)? => {
                            Some(instant_us(&qs.minus_duration(request.interval)?)?)
                        }
                        _ => None,
                    };
                    let from = first.unwrap_or(time);
                    let origin = request.origin(time, dummy)?;
                    bins.insert(if categories {
                        Bins::Categories(resample::Categories::new(from, request.freq, origin)?)
                    } else {
                        let method = &request.query.resample_method;
                        Bins::Numbers(resample::Aggregation::new(
                            method,
                            from,
                            request.freq,
                            origin,
                        )?)
                    })
                }
            };
            if let Some(first) = first {
                bins.repeat(first, &value)?;
            }
            bins.push(time, &value)?;
            last = Some((time, value));
            Ok(())
        };
        let mut empty = true;
        for (start, end) in request.ranges {
            let dropna = request.query.dropna;
            self.visit_slots(
                request.key,
                start.as_ref(),
                end.as_ref(),
                dropna,
                |dt, value| {
                    empty = false;
                    // `pd.to_numeric` of the date-times of the records: microseconds.
                    let value = if request.key == DATE_TIME {
                        Value::from(instant_us(dt)?)
                    } else {
                        value
                    };
                    push(instant_us(dt)?, value, false)
                },
            )?;
        }
        if empty {
            let dummy = match request.start.or(request.end) {
                Some(dt) => instant_us(dt)?,
                None => instant_us(&now()?)?,
            };
            push(dummy, Value::None, true)?;
        }
        if !numeric {
            return Ok(None);
        }
        let mut bins = bins.ok_or_else(|| DataError::runtime("Missing resampling origin"))?;
        if let (Some(qe), Some((time, value))) = (request.query_end, last)
            && time < instant_us(qe)?
        {
            bins.repeat(instant_us(qe)?, &value)?;
        }
        let fill = request.query.fill_method.as_deref();
        let mut resampled = match bins {
            Bins::Categories(bins) => {
                let start = request.start.map(instant_us).transpose()?;
                let end = request.end.map(instant_us).transpose()?;
                return bins
                    .finish(fill, start, end.map(|e| e - US_PER_SECOND))
                    .map(Some);
            }
            Bins::Numbers(bins) => bins.finish()?,
        };
        resampled.values = match fill.unwrap_or("time") {
            "linear" | "time" => resample::interpolate_time(&resampled.index, &resampled.values),
            "ffill" => resample::ffill(&resampled.values),
            "bfill" => resample::bfill(&resampled.values),
            _ => resampled.values,
        };
        Ok(Some(resampled))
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
        if start >= end {
            return Ok(0);
        }
        // Keep the edit atomic until all pages have been checked. The store
        // does not change until save, so only keys have to stay resident.
        let mut removed = BTreeSet::new();
        let resident = self.loaded.is_some_and(|(a, b)| a <= start && end <= b);
        if !resident && let Some(mut store) = self.store.take() {
            let result = self.readable_keys(store.as_mut(), start, end, usize::MAX);
            self.store = Some(store);
            let (keys, _) = result?;
            removed.extend(keys.into_iter().filter(|ts| !self.deleted.contains(ts)));
        }
        self.revision += 1;
        self.order_records();
        let lo = self.timestamps.partition_point(|ts| Bound::At(*ts) < start);
        let hi = self
            .timestamps
            .partition_point(|ts| Bound::At(*ts) < end)
            .max(lo);
        removed.extend(self.timestamps[lo..hi].iter().copied());
        self.records.drain(lo..hi);
        for ts in self.timestamps.drain(lo..hi) {
            self.dirty.remove(&ts);
        }
        let count = removed.len();
        if self.db_enabled() {
            // Pending inserts stay in the logical count until their matching
            // deletion is flushed. Reinsertion cancels the tombstone.
            self.deleted.append(&mut removed);
        } else {
            for ts in removed {
                self.new.remove(&ts);
            }
        }
        Ok(count)
    }

    /// The keys of at most `limit` stored records of a range that deletions remove, and
    /// where the range goes on. Records that cannot be read stay in the database.
    fn readable_keys(
        &mut self,
        store: &mut dyn RecordStore,
        start: Bound,
        end: Bound,
        limit: usize,
    ) -> Result<(Vec<DbTimestamp>, Bound)> {
        let mut keys = Vec::new();
        let mut unreadable = Unreadable::default();
        let mut next = end;
        store.scan(&self.namespace, start, end, false, &mut |ts, dump, _| {
            if self.deleted.contains(&ts) || self.position(ts).is_some() {
                keys.push(ts);
            } else {
                match dump.and_then(|dump| self.read_stored(ts, &dump)) {
                    Ok(_) => keys.push(ts),
                    Err(error) => unreadable.push(ts, error.class),
                }
            }
            if keys.len() < limit {
                return Ok(true);
            }
            next = Bound::At(ts.after());
            Ok(false)
        })?;
        self.note_unreadable(unreadable);
        Ok((keys, next))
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
        self.prepare_delete(key, start, end)?();
        Ok(())
    }

    /// Validate and stage a deletion without changing any visible value.
    ///
    /// # Errors
    /// Invalid keys, values, bounds or failed storage reads.
    pub fn prepare_delete<'a>(
        &'a mut self,
        key: &str,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
    ) -> Result<impl FnOnce() + use<'a>> {
        let start = Self::bound_ts(start)?.map_or(Bound::Start, Bound::At);
        let end = Self::bound_ts(end)?.map_or(Bound::End, Bound::At);
        self.prepare_delete_where(key, start, end, |_| true)
    }

    /// [`Self::prepare_delete`] in the records of a range that `selected` accepts.
    pub(crate) fn prepare_delete_where<'a, F: Fn(DbTimestamp) -> bool>(
        &'a mut self,
        key: &str,
        start: Bound,
        end: Bound,
        selected: F,
    ) -> Result<impl FnOnce() + use<'a, F>> {
        self.validate_key_writable(key)?;
        let is_field = self.class.model.fields.iter().any(|f| f.name == key);
        let class = self.class.clone();
        let mut changed = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.scan(start, end, false, |ts, record, cost| {
            let present = if is_field {
                !matches!(class.get_or_none(record, key), Value::None)
            } else {
                record.configured_value(key).is_some()
            };
            if present && selected(ts) {
                charge(
                    &mut remaining,
                    if cost == 0 {
                        value_bytes(&class.dump(record)?)
                    } else {
                        cost
                    },
                )?;
                let mut row = record.clone();
                class.delete(&mut row, key)?;
                changed.push((ts, row));
            }
            Ok(true)
        })?;
        Ok(move || {
            self.revision += 1;
            for (ts, row) in changed {
                if let Some(pos) = self.position(ts) {
                    self.records[pos] = row;
                } else {
                    self.append(ts, row);
                }
                self.dirty.insert(ts);
            }
        })
    }

    // ---------------------------------------------------------------- dict and JSON

    /// `to_dict()`: `{"records": [record.model_dump(), ...]}`.
    ///
    /// # Errors
    ///
    /// The exception of a computed field; an error of the store.
    pub fn to_dict(&mut self) -> Result<Value> {
        let class = self.class.clone();
        let mut records = Vec::new();
        let mut remaining = MAX_RANGE_BYTES;
        self.visit_records(Bound::Start, Bound::End, |record| {
            let dump = class.dump(record)?;
            charge(&mut remaining, value_bytes(&dump))?;
            records.push(dump);
            Ok(())
        })?;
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
        if self.records.len() - self.dirty.len() > CACHE_ROWS || self.clean_bytes > CACHE_BYTES {
            self.evict_clean();
        }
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
            let bytes: usize = rows.iter().map(|(_, v)| value_bytes(v)).sum();
            if store.save_records(&self.namespace, rows)? != count {
                return Err(DataError::runtime("Incomplete database write"));
            }
            self.clean_bytes = self.clean_bytes.saturating_add(bytes);
            for _ in 0..count {
                if let Some(ts) = self.dirty.pop_first() {
                    self.new.remove(&ts);
                    self.unreadable.remove(&ts);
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
        self.saved = self.revision;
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

    /// Warm a bounded window ending at the newest stored second. Returns
    /// whether any uncached records were read. Zero hours disables warming.
    ///
    /// # Errors
    /// A backend or validation error in the recent window.
    pub fn load(&mut self) -> Result<bool> {
        let hours = self
            .store
            .as_ref()
            .and_then(|s| s.config())
            .and_then(|c| c.initial_load_window_h)
            .unwrap_or(DEFAULT_INITIAL_HOURS);
        if hours <= 0 {
            return Ok(false);
        }
        let Some(last) = self.stored_edge(Bound::Start, Bound::End, true)? else {
            return Ok(false);
        };
        let end = last.after();
        let start = DbTimestamp(end.0.saturating_sub(hours.saturating_mul(3600)));
        let capacity = CACHE_ROWS.saturating_sub(self.records.len() - self.dirty.len());
        let mut remaining = CACHE_BYTES.saturating_sub(self.clean_bytes);
        if capacity == 0 || remaining == 0 {
            return Ok(false);
        }
        let mut rows = 0;
        self.scan(Bound::At(start), Bound::At(end), true, |_, _, cost| {
            if cost > 0 {
                rows += 1;
                remaining = remaining.saturating_sub(cost);
            }
            Ok(rows < capacity && remaining > 0)
        })?;
        self.order_records();
        Ok(rows != 0)
    }

    /// `db_keep_duration()` in whole hours (`keep_duration_h`), `None` forever.
    #[must_use]
    pub fn db_keep_hours(&self) -> Option<i64> {
        self.settings.keep_duration_h
    }

    /// `db_vacuum(keep_hours, keep_timestamp)`: deletes the records before the cutoff;
    /// returns how many. The hours count from the newest record, at most from now. Of two
    /// limits the later cutoff holds.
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
                None => {
                    eos_log::info!(
                        MODULE,
                        "Vacuum requested for database '{}' but keep limit is infinite.",
                        self.namespace
                    );
                    return Ok(0);
                }
                Some(h) => Some(h),
            },
            (h, _) => h,
        };
        let mut cutoff = keep_timestamp.unwrap_or(Bound::Start);
        if let Some(hours) = keep_hours {
            let (_, max) = self.db_timestamp_range()?;
            let Some(max) = max else {
                self.db_save_records()?;
                return Ok(0);
            };
            cutoff = cutoff.max(if hours <= 0 {
                Bound::End
            } else {
                let units = eos_time::datetime::Units {
                    hours: eos_time::timedelta::Num::Int(hours),
                    ..eos_time::datetime::Units::default()
                };
                Bound::At(DbTimestamp::from_datetime(
                    &newest_or_now(max)?.subtract(&units)?,
                )?)
            });
        }
        if !self.db_enabled() {
            let deleted = self.delete_range(Bound::Start, cutoff)?;
            self.log_vacuum(deleted, cutoff);
            return Ok(deleted);
        }
        self.order_records();
        // Keep only timestamps from one page. Drop an expired dirty row or
        // tombstone only after the backend has committed its deletion.
        let mut deleted = 0;
        let mut next = Bound::Start;
        let result = (|| -> Result<()> {
            while next < cutoff {
                let Some(mut store) = self.store.take() else {
                    break;
                };
                let batch = batch_size(store.config().as_ref());
                let page = self
                    .readable_keys(store.as_mut(), next, cutoff, batch)
                    .and_then(|(keys, after)| {
                        if store.delete_records(&self.namespace, &keys)? != keys.len() {
                            return Err(DataError::runtime("Incomplete database deletion"));
                        }
                        Ok((keys, after))
                    });
                self.store = Some(store);
                let (keys, after) = page?;
                for ts in keys {
                    if !self.deleted.remove(&ts) {
                        deleted += 1;
                    }
                }
                next = after;
            }
            Ok(())
        })();
        // Drain the committed prefix once. Removing individual records from
        // a long sorted vector would make an expired import quadratic.
        let expired = self.timestamps.partition_point(|t| Bound::At(*t) < next);
        self.records.drain(..expired);
        for ts in self.timestamps.drain(..expired) {
            self.dirty.remove(&ts);
            if self.new.remove(&ts) {
                deleted += 1;
            }
        }
        result?;
        self.db_save_records()?;
        self.log_vacuum(deleted, cutoff);
        Ok(deleted)
    }

    fn log_vacuum(&self, deleted: usize, cutoff: Bound) {
        let before = match cutoff {
            Bound::Start => "UNBOUND_START".to_owned(),
            Bound::At(ts) => ts.to_string(),
            Bound::End => "UNBOUND_END".to_owned(),
        };
        eos_log::info!(
            MODULE,
            "Vacuumed {deleted} old records from database '{}' (before {before})",
            self.namespace
        );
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
        if !tiers.is_empty() {
            self.db_save_records()?;
        }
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
        let newest = newest_or_now(max)?;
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
        if existing <= resampled_count {
            let mut misaligned = false;
            self.visit_records(Bound::At(window_start), Bound::At(window_end), |row| {
                if let Some(dt) = row.date_time() {
                    let epoch = crate::timestamp::int_of_seconds(dt.timestamp()?)?;
                    misaligned |= epoch % interval_sec != 0;
                }
                Ok(())
            })?;
            let mut deleted = 0;
            if misaligned {
                let mut reinserted = 0;
                let mut next = Bound::At(window_start);
                let end = Bound::At(window_end);
                let class = self.class.clone();
                let writable = class.record_keys_writable();
                while let Some(first) = self.stored_edge(next, end, false)? {
                    let start = floor_div(first.0, interval_sec) * interval_sec;
                    let stop = DbTimestamp(start.saturating_add(interval_sec.saturating_mul(128)));
                    let hi = end.min(Bound::At(stop));
                    let mut buckets: BTreeMap<i64, Vec<(String, Value)>> = BTreeMap::new();
                    self.visit_records(next, hi, |record| {
                        let Some(dt) = record.date_time() else {
                            return Ok(());
                        };
                        let epoch = crate::timestamp::int_of_seconds(dt.timestamp()?)?;
                        let snapped = floor_div(epoch, interval_sec) * interval_sec;
                        let bucket = buckets.entry(snapped).or_default();
                        for key in &writable {
                            if key != DATE_TIME
                                && !bucket.iter().any(|(k, _)| k == key)
                                && let Ok(value) = class.get(record, key)
                                && !matches!(value, Value::None)
                            {
                                bucket.push((key.clone(), value));
                            }
                        }
                        Ok(())
                    })?;
                    reinserted += buckets.len();
                    deleted += self.replace_buckets(next, hi, interval_sec, buckets)?;
                    next = hi;
                }
                eos_log::info!(
                    MODULE,
                    "Rewrote sparse window in namespace '{}' tier {}: deleted={deleted}, \
                     reinserted={reinserted} buckets (window={}..{})",
                    self.namespace,
                    target_interval.str(),
                    window_start.to_datetime()?.str()?,
                    window_end.to_datetime()?.str()?
                );
            }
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
            let array = match self.resampled_series(&key, &query) {
                Ok(series) => series.values,
                Err(e) if e.is_key_error() || e.is_type_error() || e.is_value_error() => {
                    eos_log::error!(MODULE, "key_to_array failed for {key}: {}", e.py_str());
                    continue;
                }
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
        // Keep interpolation global (gaps can span pages) but never stage the
        // full set of replacement records or deletions as pending writes.
        let mut deleted = 0;
        for (page, times) in stamps.chunks(128).enumerate() {
            let mut buckets = BTreeMap::new();
            for (offset, &epoch) in times.iter().enumerate() {
                let values = compacted
                    .iter()
                    .filter_map(|(k, column)| {
                        let value = column.get(page * 128 + offset)?;
                        // `key_to_array` has None for a missing number.
                        let missing = matches!(value, Value::None)
                            || matches!(column, Column::Float(_)) && is_na(&value);
                        (!missing).then(|| (k.clone(), value))
                    })
                    .collect();
                buckets.insert(epoch, values);
            }
            let start = Bound::At(DbTimestamp(times[0]));
            let end = Bound::At(DbTimestamp(
                stamps
                    .get((page + 1) * 128)
                    .copied()
                    .unwrap_or(window_end.0),
            ));
            deleted += self.replace_buckets(start, end, interval_sec, buckets)?;
        }
        self.set_compact_state(interval_sec, new_cutoff)?;
        eos_log::info!(
            MODULE,
            "Compacted tier {}: deleted {deleted} records in namespace '{}' (window={}..{}, \
             reinserted={})",
            target_interval.str(),
            self.namespace,
            start_dt.str()?,
            end_dt.str()?,
            stamps.len()
        );
        Ok(deleted)
    }

    /// Replaces the records of `[start, end)`, which ends with a bucket, by one per bucket. A
    /// bucket whose key holds a stored record that cannot be read stays as it is: the compacted
    /// record would overwrite it.
    fn replace_buckets(
        &mut self,
        start: Bound,
        end: Bound,
        interval_sec: i64,
        mut buckets: BTreeMap<i64, Vec<(String, Value)>>,
    ) -> Result<usize> {
        let mut kept = Vec::new();
        for &epoch in buckets.keys() {
            if self.is_unreadable(DbTimestamp(epoch))? {
                kept.push(epoch);
            }
        }
        for epoch in &kept {
            buckets.remove(epoch);
        }
        let mut rows = Vec::new();
        for (epoch, values) in buckets {
            if !values.is_empty() {
                let mut data = vec![(
                    DATE_TIME.to_owned(),
                    from_datetime(DbTimestamp(epoch).to_datetime()?),
                )];
                data.extend(values);
                rows.push(self.class.create(data)?);
            }
        }
        let mut deleted = 0;
        let mut from = start;
        for epoch in kept {
            deleted += self.delete_range(from, Bound::At(DbTimestamp(epoch)))?;
            from = Bound::At(DbTimestamp(epoch.saturating_add(interval_sec)));
        }
        deleted += self.delete_range(from, end)?;
        for row in rows {
            self.insert_new(row, true)?;
        }
        self.db_save_records()?;
        Ok(deleted)
    }
}

/// The arguments of one `key_to_series`, normalized, and what it reads.
struct Resampling<'a> {
    key: &'a str,
    query: &'a SeriesQuery,
    interval: &'a Duration,
    freq: i64,
    start: Option<&'a DateTime>,
    end: Option<&'a DateTime>,
    query_start: Option<&'a DateTime>,
    query_end: Option<&'a DateTime>,
    ranges: &'a [(Option<DateTime>, Option<DateTime>)],
}

impl Resampling<'_> {
    /// The origin of the bins: the start of the query, else the first sample, aligned to
    /// the interval if asked for. The day of the only instant without a sample.
    fn origin(&self, first: i64, dummy: bool) -> Result<i64> {
        if self.start.is_none() && dummy {
            let day = 86_400 * US_PER_SECOND;
            return Ok(floor_div(first, day) * day);
        }
        let stamp = self.start.map(instant_us).transpose()?.unwrap_or(first);
        let seconds = crate::timestamp::int_of_seconds(self.interval.total_seconds())?;
        if !self.query.align_to_interval || seconds <= 0 {
            return Ok(stamp);
        }
        let epoch = crate::timestamp::int_of_seconds(datetime_utc(stamp)?.timestamp()?)?;
        floor_div(epoch, seconds)
            .checked_mul(seconds)
            .and_then(|v| v.checked_mul(US_PER_SECOND))
            .ok_or_else(|| DataError::not_supported("interval alignment overflow"))
    }
}

enum Bins {
    Numbers(resample::Aggregation),
    Categories(resample::Categories),
}

impl Bins {
    fn repeat(&mut self, time: i64, value: &Value) -> Result<()> {
        match self {
            Self::Numbers(_) => self.push(time, value),
            Self::Categories(bins) => bins.repeat(time, value),
        }
    }

    fn push(&mut self, time: i64, value: &Value) -> Result<()> {
        match self {
            Self::Numbers(bins) => bins.push(
                time,
                crate::series::numeric_of(value),
                matches!(value, Value::Bool(_)),
            ),
            Self::Categories(bins) => bins.push(time, value),
        }
    }
}

/// One value of `to_numpy(dtype=float, na_value=nan)` of an object column.
fn float_or_nan(value: &Value) -> Result<Value> {
    Ok(Value::Float(match value {
        Value::None => f64::NAN,
        Value::Float(x) => *x,
        Value::Bool(x) => f64::from(u8::from(*x)),
        Value::Int(x) => x
            .to_f64()
            .ok_or_else(|| DataError::new("OverflowError", "int too large to convert to float"))?,
        other => {
            return Err(DataError::type_error(format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            )));
        }
    }))
}

fn next_second(dt: &DateTime) -> Result<DateTime> {
    let one = eos_time::datetime::Units {
        seconds: eos_time::timedelta::Num::Int(1),
        ..eos_time::datetime::Units::default()
    };
    Ok(dt.add(&one)?)
}

/// `min(db_max.to_datetime(), now)`: a record of the future, e.g. of a forecast or a
/// device with a wrong clock, does not make others old.
fn newest_or_now(db_max: DbTimestamp) -> Result<DateTime> {
    datetime_utc(db_max.instant().min(instant_us(&now()?)?))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_remembers_a_bounded_number_of_unreadable_records() {
        let mut rows = Unreadable::default();
        for i in 0..3 * UNREADABLE_NOTES as i64 {
            rows.push(DbTimestamp(i), "ValueError".into());
        }
        assert_eq!(rows.rows.len(), UNREADABLE_NOTES);
        assert_eq!(rows.more, 2 * UNREADABLE_NOTES);
    }
}
