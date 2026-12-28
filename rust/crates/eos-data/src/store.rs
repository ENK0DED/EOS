//! The storage a sequence keeps its records in (`DatabaseRecordProtocolMixin` of
//! `core/databaseabc.py` over the backend `Database`).
//!
//! Records cross the trait as their `model_dump()` (a dict [`Value`]) keyed by
//! [`DbTimestamp`], metadata as text per key.

use std::collections::{BTreeMap, HashMap};

use eos_pydantic::value::Value;

pub use crate::database::DatabaseStore;
use crate::error::{DataError, Result};
use crate::timestamp::{Bound, DbTimestamp};

/// Keep one transaction bounded even for very large configured batches.
pub(crate) fn batch_size(config: Option<&eos_database::backend::DatabaseConfig>) -> usize {
    config.map_or(100, |c| c.batch_size.clamp(1, 128) as usize)
}

// Limit conversions that retain the whole result. A streaming query can
// discard each batch and keep walking the key range.
pub(crate) const MAX_RANGE_BYTES: usize = 2 << 30;

pub(crate) fn range_too_large() -> DataError {
    DataError::new(
        "MemoryError",
        "Database range too large to materialize. Request a shorter range.",
    )
}

/// The visitor of [`RecordStore::scan`].
pub type Visitor<'a> = &'a mut dyn FnMut(DbTimestamp, Result<Value>, usize) -> Result<bool>;

/// The records of one namespace in a store.
pub trait RecordStore {
    /// The records with `start <= timestamp < end`, in timestamp order.
    ///
    /// # Errors
    ///
    /// An error of the backend.
    fn load_range(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
    ) -> Result<Vec<(DbTimestamp, Value)>>;

    /// Scan in either order without retaining every dump. The visitor gets the record,
    /// or why it cannot be read, and its raw plus expanded bytes (0: not known). It
    /// returns false to stop at the current row. Persistent implementations stream pages
    /// and stop reading them immediately.
    ///
    /// # Errors
    /// The first store or visitor error.
    fn scan(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
        visit: Visitor<'_>,
    ) -> Result<()> {
        let mut rows = self.load_range(namespace, start, end)?;
        if reverse {
            rows.reverse();
        }
        for (ts, record) in rows {
            if !visit(ts, Ok(record), 0)? {
                break;
            }
        }
        Ok(())
    }

    /// The first at most `limit` keys of a half-open range.
    ///
    /// # Errors
    /// A backend error.
    fn timestamps(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        limit: usize,
    ) -> Result<Vec<DbTimestamp>> {
        Ok(self
            .load_range(namespace, start, end)?
            .into_iter()
            .take(limit)
            .map(|(ts, _)| ts)
            .collect())
    }

    /// A page of keys in the requested direction, for skipping pending deletions.
    ///
    /// # Errors
    /// An error of the backend.
    fn timestamp_page(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<DbTimestamp>> {
        if !reverse {
            return self.timestamps(namespace, start, end, limit);
        }
        Ok(self
            .load_range(namespace, start, end)?
            .into_iter()
            .rev()
            .take(limit)
            .map(|(ts, _)| ts)
            .collect())
    }

    /// First (or last in reverse) timestamp in a half-open range.
    ///
    /// # Errors
    /// An error of the backend.
    fn edge(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
    ) -> Result<Option<DbTimestamp>> {
        let rows = self.load_range(namespace, start, end)?;
        Ok(if reverse { rows.last() } else { rows.first() }.map(|(ts, _)| *ts))
    }

    /// The backend's folder for the admin statistics.
    fn storage_path(&self) -> String {
        String::new()
    }

    /// Whether new records are compressed.
    fn compression(&self) -> bool {
        false
    }

    /// The database section of a configured backend.
    fn config(&self) -> Option<eos_database::backend::DatabaseConfig> {
        None
    }

    /// The database, for a writer with a connection of its own.
    fn database(&self) -> Option<eos_database::database::DatabaseEnv> {
        None
    }

    /// Additional fields of the backend's statistics, in insertion order.
    ///
    /// # Errors
    /// An error of the backend.
    fn backend_stats(&mut self, _namespace: &str) -> Result<Vec<(String, Value)>> {
        Ok(Vec::new())
    }

    /// Writes (inserts or replaces) the records; returns how many it wrote.
    ///
    /// # Errors
    ///
    /// An error of the backend. Earlier batches may have committed. Repeating
    /// an insert or replacement with the same timestamp and value is safe.
    fn save_records(
        &mut self,
        namespace: &str,
        records: Vec<(DbTimestamp, Value)>,
    ) -> Result<usize>;

    /// Deletes the records at these timestamps; returns how many it deleted.
    ///
    /// # Errors
    ///
    /// An error of the backend.
    fn delete_records(&mut self, namespace: &str, timestamps: &[DbTimestamp]) -> Result<usize>;

    /// The number of records with `start <= timestamp < end`.
    ///
    /// # Errors
    ///
    /// An error of the backend.
    fn count_records(&mut self, namespace: &str, start: Bound, end: Bound) -> Result<usize>;

    /// The metadata text stored under `key`.
    ///
    /// # Errors
    ///
    /// An error of the backend.
    fn metadata(&mut self, namespace: &str, key: &str) -> Result<Option<String>>;

    /// Stores the metadata text under `key`.
    ///
    /// # Errors
    ///
    /// An error of the backend.
    fn set_metadata(&mut self, namespace: &str, key: &str, value: &str) -> Result<()>;

    /// The name of the backend class (`db_get_stats()["backend"]`).
    fn backend_name(&self) -> &str;
}

/// A store in memory.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    records: HashMap<String, BTreeMap<DbTimestamp, Value>>,
    metadata: HashMap<(String, String), String>,
}

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn in_range(ts: DbTimestamp, start: Bound, end: Bound) -> bool {
        Bound::At(ts) >= start && Bound::At(ts) < end
    }
}

impl RecordStore for MemoryStore {
    fn scan(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
        visit: Visitor<'_>,
    ) -> Result<()> {
        if let Some(rows) = self.records.get(namespace) {
            let mut rows = rows
                .iter()
                .filter(|(ts, _)| Self::in_range(**ts, start, end));
            while let Some((&ts, row)) = if reverse {
                rows.next_back()
            } else {
                rows.next()
            } {
                if !visit(ts, Ok(row.clone()), 0)? {
                    break;
                }
            }
        }
        Ok(())
    }

    fn timestamps(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        limit: usize,
    ) -> Result<Vec<DbTimestamp>> {
        Ok(self
            .records
            .get(namespace)
            .into_iter()
            .flat_map(|rows| rows.keys())
            .copied()
            .filter(|ts| Self::in_range(*ts, start, end))
            .take(limit)
            .collect())
    }

    fn edge(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
        reverse: bool,
    ) -> Result<Option<DbTimestamp>> {
        let Some(rows) = self.records.get(namespace) else {
            return Ok(None);
        };
        let mut keys = rows
            .keys()
            .copied()
            .filter(|ts| Self::in_range(*ts, start, end));
        Ok(if reverse {
            keys.next_back()
        } else {
            keys.next()
        })
    }

    fn load_range(
        &mut self,
        namespace: &str,
        start: Bound,
        end: Bound,
    ) -> Result<Vec<(DbTimestamp, Value)>> {
        Ok(self
            .records
            .get(namespace)
            .map(|records| {
                records
                    .iter()
                    .filter(|(ts, _)| Self::in_range(**ts, start, end))
                    .map(|(ts, v)| (*ts, v.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn save_records(
        &mut self,
        namespace: &str,
        records: Vec<(DbTimestamp, Value)>,
    ) -> Result<usize> {
        let target = self.records.entry(namespace.to_owned()).or_default();
        let count = records.len();
        for (ts, value) in records {
            target.insert(ts, value);
        }
        Ok(count)
    }

    fn delete_records(&mut self, namespace: &str, timestamps: &[DbTimestamp]) -> Result<usize> {
        let Some(target) = self.records.get_mut(namespace) else {
            return Ok(0);
        };
        Ok(timestamps
            .iter()
            .filter(|ts| target.remove(ts).is_some())
            .count())
    }

    fn count_records(&mut self, namespace: &str, start: Bound, end: Bound) -> Result<usize> {
        Ok(self.records.get(namespace).map_or(0, |records| {
            records
                .keys()
                .filter(|ts| Self::in_range(**ts, start, end))
                .count()
        }))
    }

    fn metadata(&mut self, namespace: &str, key: &str) -> Result<Option<String>> {
        Ok(self
            .metadata
            .get(&(namespace.to_owned(), key.to_owned()))
            .cloned())
    }

    fn set_metadata(&mut self, namespace: &str, key: &str, value: &str) -> Result<()> {
        self.metadata
            .insert((namespace.to_owned(), key.to_owned()), value.to_owned());
        Ok(())
    }

    fn backend_name(&self) -> &str {
        "MemoryStore"
    }
}
