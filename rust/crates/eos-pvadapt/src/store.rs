//! prediction/pvakkuadaptstore.py. A connection belongs to one worker. A batch of
//! sample or issue writes is atomic. The same schema works in memory and on disk.

use crate::error::{Error, Result};
use crate::quality::{Observations, stage};
use crate::time::{
    DAY, HOUR, QUARTER, Us, Zone, floor, from_milliseconds as instant, milliseconds as ms,
    parse_instant,
};
use crate::trend::{FEATURES, TrendSample};
use eos_database::sqlite3::{Connection, Param, SqlValue};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// A measurement before import, with its source time.
#[derive(Clone, Debug)]
pub struct Sample {
    /// Channel name.
    pub key: String,
    /// Source time.
    pub time: Us,
    /// Missing and invalid readings have no power.
    pub value: Option<f64>,
    /// Measurement quality status.
    pub quality: String,
}

/// A previously received measurement.
#[derive(Clone, Debug)]
pub struct Stored {
    /// Source time in milliseconds.
    pub time_ms: i64,
    /// Receipt of this revision.
    pub available_ms: i64,
    /// Channel value.
    pub value: Option<f64>,
    /// Quality of this revision.
    pub quality: String,
}

const TABLES: [&str; 7] = [
    "samples",
    "forecasts",
    "baselines",
    "latest",
    "metadata",
    "longforecasts",
    "weather",
];
const SCHEMA: [&str; 9] = [
    "CREATE TABLE samples(key TEXT,time_ms INTEGER,value REAL,quality TEXT,available_ms INTEGER,PRIMARY KEY(key,time_ms))",
    "CREATE TABLE forecasts(id INTEGER PRIMARY KEY AUTOINCREMENT,signature TEXT,issue_ms INTEGER,target_ms INTEGER,stage INTEGER,lead_minutes REAL,payload TEXT,actual_w REAL,reference_actual_w REAL,available_ms INTEGER,updated_ms INTEGER,UNIQUE(signature,target_ms,stage))",
    "CREATE INDEX training ON forecasts(signature,issue_ms,target_ms)",
    "CREATE TABLE baselines(signature TEXT,target_ms INTEGER,issue_ms INTEGER,payload TEXT,PRIMARY KEY(signature,target_ms))",
    "CREATE TABLE latest(target_ms INTEGER PRIMARY KEY,issue_ms INTEGER,payload TEXT)",
    "CREATE TABLE metadata(key TEXT PRIMARY KEY,payload TEXT)",
    "CREATE TABLE longforecasts(signature TEXT,target_ms INTEGER,issue_ms INTEGER,payload TEXT,PRIMARY KEY(signature,target_ms,issue_ms))",
    "CREATE TABLE weather(issue_ms INTEGER PRIMARY KEY,digest TEXT UNIQUE,payload TEXT)",
    "CREATE TABLE accuracy(signature TEXT,day_ms INTEGER,stage INTEGER,n INTEGER,adaptive_error REAL,raw_error REAL,first_ms INTEGER,last_ms INTEGER,known_ms INTEGER,PRIMARY KEY(signature,day_ms,stage))",
];
// Keep native summaries out of the reference storage counts. At most eight
// rows per UTC day and signature survive for two years, even after reset.
pub(crate) const ACCURACY_DAYS: i64 = 730;

fn accuracy_start(now: Us) -> i64 {
    ms(floor(now, DAY) - (ACCURACY_DAYS - 1) * DAY)
}

// Each forecast already holds the closest issue in its stage. Both errors
// must use exactly the same targets, including the daylight filter. Keep
// the last receipt/update so replay cannot see a later label.
const SUMMARIZE_DAY: &str = "INSERT INTO accuracy
         SELECT signature,day_ms,stage,count(*),sum(abs(adaptive-actual_w)),
                sum(abs(raw-actual_w)),min(target_ms),max(target_ms),
                max(max(updated_ms,coalesce(available_ms,updated_ms),target_ms+900000))
         FROM (
             SELECT signature,target_ms,stage,actual_w,available_ms,updated_ms,
                    target_ms-((target_ms%86400000+86400000)%86400000) AS day_ms,
                    json_extract(payload,'$.plant_raw_w') AS raw,
                    json_extract(payload,'$.plant_adaptive_w') AS adaptive
             FROM forecasts
             WHERE issue_ms<target_ms AND stage IN (15,30,45,60,75,90,105,120)
             AND actual_w>=0 AND updated_ms IS NOT NULL
             AND signature=? AND target_ms>=? AND target_ms<?
             AND json_type(payload,'$.plant_raw_w') IN ('real','integer')
             AND json_type(payload,'$.plant_adaptive_w') IN ('real','integer')
         )
         WHERE actual_w>50 OR raw>50
         GROUP BY signature,day_ms,stage";

/// PVLearningStore. Drop closes the connection.
pub struct Store {
    db: Connection,
    persistent: bool,
}

fn malformed() -> Error {
    Error::port("Invalid adaptive PV database record")
}
fn integer(v: &SqlValue) -> Result<i64> {
    if let SqlValue::Int(i) = v {
        Ok(*i)
    } else {
        Err(malformed())
    }
}
fn text(v: &SqlValue) -> Result<&str> {
    if let SqlValue::Text(s) = v {
        Ok(s)
    } else {
        Err(malformed())
    }
}
fn number(v: &SqlValue) -> Result<Option<f64>> {
    match v {
        SqlValue::Null => Ok(None),
        SqlValue::Float(f) => Ok(Some(*f)),
        SqlValue::Int(i) => Ok(Some(*i as f64)),
        _ => Err(malformed()),
    }
}
fn decode(v: &SqlValue) -> Result<Value> {
    serde_json::from_str(text(v)?).map_err(|_| malformed())
}
fn payload(v: &SqlValue) -> Result<Value> {
    let obj = decode(v)?;
    if !obj.is_object() {
        return Err(malformed());
    }
    Ok(obj)
}
fn param(value: Option<f64>) -> String {
    value
        .filter(|x| x.is_finite())
        .map(|x| x.to_string())
        .unwrap_or_default()
}

impl Store {
    /// Open an owned SQLite archive, or the NoDB in-memory equivalent.
    pub fn open(path: Option<&Path>) -> Result<Self> {
        let mut db = Connection::connect(
            path.map_or(b":memory:" as &[u8], |p| p.as_os_str().as_encoded_bytes()),
        )?;
        db.execute("PRAGMA trusted_schema=OFF", &[])?;
        let mut store = Self {
            db,
            persistent: path.is_some(),
        };
        // SQLite is in autocommit mode. Lock before inspecting the schema so
        // concurrent openers cannot observe a partially initialized archive.
        store.atomic(Self::initialize)?;
        if path.is_some() {
            store.db.enable_local_wal()?;
        }
        Ok(store)
    }

    /// Open an archive only to read it: `None` for an empty file, which gets no schema.
    ///
    /// # Errors
    /// A file that cannot be opened or is no archive.
    pub fn open_read_only(path: &Path) -> Result<Option<Self>> {
        let mut db = Connection::connect_read_only(path.as_os_str().as_encoded_bytes())?;
        db.execute("PRAGMA trusted_schema=OFF", &[])?;
        let mut store = Self {
            db,
            persistent: true,
        };
        Ok(store.has_schema()?.then_some(store))
    }

    fn initialize(&mut self) -> Result<()> {
        if !self.has_schema()? {
            for sql in SCHEMA
                .into_iter()
                .chain(["PRAGMA application_id=1162826544"])
            {
                self.db.execute(sql, &[])?;
            }
        }
        Ok(())
    }

    /// Whether the file is an archive, `false` for an empty one.
    fn has_schema(&mut self) -> Result<bool> {
        let db = &mut self.db;
        let schema = db.execute(
            "SELECT substr(sql,1,1024)
             FROM sqlite_schema
             WHERE name NOT LIKE 'sqlite_%'
             ORDER BY rowid LIMIT 10",
            &[],
        )?;
        if schema.is_empty() {
            return Ok(false);
        }
        if schema.len() != SCHEMA.len()
            || schema
                .iter()
                .zip(SCHEMA)
                .any(|(row, sql)| !matches!(row.as_slice(),[SqlValue::Text(s)] if s==sql))
            || db.execute("PRAGMA application_id", &[])? != [vec![SqlValue::Int(1162826544)]]
        {
            return Err(Error::port("Foreign adaptive PV database"));
        }
        Ok(true)
    }

    fn execute(&mut self, sql: &str, params: &[&str]) -> Result<Vec<Vec<SqlValue>>> {
        Ok(self.db.execute(
            sql,
            &params.iter().map(|s| Param::Text(s)).collect::<Vec<_>>(),
        )?)
    }

    pub(crate) fn atomic<T>(&mut self, body: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.db.execute("BEGIN IMMEDIATE", &[])?;
        let outcome = body(self).and_then(|v| {
            self.db.commit()?;
            Ok(v)
        });
        if outcome.is_err() {
            self.db.rollback()?;
        }
        outcome
    }

    /// Forget derived fits and their status only. Keep issued predictions, labels and samples.
    pub fn reset_models(&mut self) -> Result<()> {
        self.execute(
            "DELETE FROM metadata WHERE key IN ('daily_models','response_models','status')",
            &[],
        )?;
        Ok(())
    }

    /// Global sample count and retained rows for this physical installation.
    pub(crate) fn training_history(&mut self, signature: &str) -> Result<(i64, Value)> {
        let rows = self.execute(
            "SELECT (SELECT COUNT(*) FROM samples),
                    (SELECT COUNT(*) FROM baselines WHERE signature=?1),
                    (SELECT COUNT(*) FROM forecasts WHERE signature=?1),
                    (SELECT COUNT(*) FROM longforecasts WHERE signature=?1),
                    (SELECT page_count FROM pragma_page_count),
                    (SELECT page_size FROM pragma_page_size)",
            &[signature],
        )?;
        let Some([count, baselines, forecasts, long, pages, size]) =
            rows.first().map(Vec::as_slice)
        else {
            return Err(malformed());
        };
        let bytes = integer(pages)?
            .checked_mul(integer(size)?)
            .ok_or_else(malformed)?;
        Ok((
            integer(count)?,
            json!({
                "baselines": integer(baselines)?,
                "forecasts": integer(forecasts)?,
                "longforecasts": integer(long)?,
                "bytes": bytes
            }),
        ))
    }

    /// Weight the daily error sums by pair count, never by number of days.
    pub(crate) fn accuracy(&mut self, signature: &str, now: Us) -> Result<Vec<Value>> {
        let rows = self.execute(
            "SELECT stage,sum(n),count(*),sum(adaptive_error)/sum(n),sum(raw_error)/sum(n),
                    min(first_ms),max(last_ms)
             FROM accuracy WHERE signature=? AND day_ms>=? AND known_ms<=?
             GROUP BY stage ORDER BY stage",
            &[
                signature,
                &accuracy_start(now).to_string(),
                &ms(now).to_string(),
            ],
        )?;
        rows.iter()
            .map(|row| {
                let [stage, n, days, adaptive, raw, first, last] = row.as_slice() else {
                    return Err(malformed());
                };
                Ok(json!({
                    "horizon_minutes": integer(stage)?,
                    "n": integer(n)?,
                    "days": integer(days)?,
                    "adaptive_mae_w": number(adaptive)?,
                    "raw_mae_w": number(raw)?,
                    "target_from_ms": integer(first)?,
                    "target_until_ms": integer(last)?
                }))
            })
            .collect()
    }

    /// Domain record counts.
    pub fn counts(&mut self) -> Result<Value> {
        let mut counts = json!({});
        for name in TABLES {
            let rows = self.execute(&format!("SELECT COUNT(*) FROM {name}"), &[])?;
            counts[name] = json!(integer(
                rows.first().and_then(|r| r.first()).ok_or_else(malformed)?
            )?);
        }
        Ok(counts)
    }

    /// Storage diagnostics.
    pub fn storage_status(&mut self) -> Result<Value> {
        Ok(json!({
            "backend": if self.persistent { "SQLite" } else { "NoDB" },
            "persistent": self.persistent,
            "namespace": "pvakkuadapt",
            "records": self.counts()?
        }))
    }

    /// Atomically replace or read named model and diagnostic data.
    pub fn metadata(&mut self, key: &str, value: Option<&Value>) -> Result<Value> {
        if let Some(value) = value {
            let data = value.to_string();
            if data.len() > 4194304 {
                return Err(Error::port("PV metadata too large"));
            }
            self.execute("INSERT OR REPLACE INTO metadata VALUES(?,?)", &[key, &data])?;
            return Ok(value.clone());
        }
        let rows = self.execute(
            "SELECT CASE WHEN length(payload)<=4194304 THEN payload END FROM metadata WHERE key=?",
            &[key],
        )?;
        rows.first()
            .and_then(|r| r.first())
            .map(decode)
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// Re-importing the same reading preserves its first receipt.
    pub fn import_samples(&mut self, samples: &[Sample], now: Us) -> Result<usize> {
        let received = ms(now);
        if samples.iter().any(|r| ms(r.time) > received) {
            return Err(Error::value("Future PV measurements cannot be imported."));
        }
        self.atomic(|s|{
            for r in samples {
                s.execute("INSERT INTO samples VALUES(?,?,NULLIF(?,''),?,?)
                     ON CONFLICT(key,time_ms)
                     DO UPDATE
                     SET value=excluded.value,quality=excluded.quality,available_ms=excluded.available_ms
                     WHERE value IS NOT excluded.value OR quality<>excluded.quality",
                    &[&r.key,&ms(r.time).to_string(),&param(r.value),&r.quality,&received.to_string()])?;
            }
            Ok(samples.len())
        })
    }

    /// Measurements through the cutoff in source order.
    pub fn samples(&mut self, key: &str, start: Us, cutoff: Us) -> Result<Vec<Stored>> {
        let rows = self.execute(
            "SELECT time_ms,available_ms,value,substr(quality,1,32)
             FROM samples
             WHERE key=?1
             AND time_ms>=?2
             AND time_ms<=?3
             AND available_ms<=?3
             ORDER BY time_ms LIMIT 3000001",
            &[key, &ms(start).to_string(), &ms(cutoff).to_string()],
        )?;
        if rows.len() > 3_000_000 {
            return Err(Error::port("Too many PV samples"));
        }
        rows.iter()
            .map(|row| {
                let [t, a, v, q] = row.as_slice() else {
                    return Err(malformed());
                };
                Ok(Stored {
                    time_ms: integer(t)?,
                    available_ms: integer(a)?,
                    value: number(v)?,
                    quality: text(q)?.to_owned(),
                })
            })
            .collect()
    }

    /// Update latest, freeze previous-day baselines and keep the nearest stage center.
    pub fn remember(
        &mut self,
        signature: &str,
        issue: Us,
        rows: &[(Us, Value)],
        zone: &Zone,
    ) -> Result<()> {
        let issued = ms(issue);
        self.atomic(|s| {
            let mut changed = BTreeSet::new();
            for (time, data) in rows {
                let target = ms(*time);
                if target < issued {
                    continue;
                }
                let mut data = data.clone();
                data.as_object_mut()
                    .ok_or_else(malformed)?
                    .insert("signature".into(), json!(signature));
                let payload = data.to_string();
                if payload.len() > 262144 {
                    return Err(Error::port("PV snapshot exceeds 256 KiB"));
                }
                let t = target.to_string();
                let i = issued.to_string();
                s.execute(
                    "INSERT OR REPLACE INTO latest VALUES(?,?,?)",
                    &[&t, &i, &payload],
                )?;
                s.execute(
                    "INSERT INTO baselines VALUES(?,?,?,?)
                     ON CONFLICT(signature,target_ms)
                     DO UPDATE
                     SET issue_ms=excluded.issue_ms,payload=excluded.payload
                     WHERE excluded.issue_ms<CAST(? AS INTEGER)",
                    &[
                        signature,
                        &t,
                        &i,
                        &payload,
                        &ms(zone.normalize(*time)?).to_string(),
                    ],
                )?;
                let lead = (target - issued) as f64 / 60000.;
                if lead < 120. {
                    let bucket = stage(lead);
                    let distance = (lead - bucket as f64 + 7.5).abs();
                    let replaced = s.execute(
                        "DELETE
                         FROM forecasts
                         WHERE signature=?
                         AND target_ms=?
                         AND stage=?
                         AND abs(lead_minutes-stage+7.5)>CAST(? AS REAL)
                         RETURNING actual_w",
                        &[signature, &t, &bucket.to_string(), &distance.to_string()],
                    )?;
                    if replaced
                        .iter()
                        .any(|r| !matches!(r.as_slice(), [SqlValue::Null]))
                    {
                        changed.insert(floor(*time, DAY));
                    }
                    // A losing issue does not consume an autoincrement ID.
                    s.execute(
                        "INSERT INTO forecasts(signature,issue_ms,target_ms,stage,
                         lead_minutes,payload,updated_ms)
                         SELECT ?1,?2,?3,?4,?5,?6,?2
                         WHERE NOT EXISTS (SELECT 1
                         FROM forecasts
                         WHERE signature=?1
                         AND target_ms=?3
                         AND stage=?4)",
                        &[
                            signature,
                            &i,
                            &t,
                            &bucket.to_string(),
                            &lead.to_string(),
                            &payload,
                        ],
                    )?;
                }
            }
            s.refresh_accuracy(signature, changed)
        })
    }

    /// Store the first future-only weather payload per digest and receipt.
    pub fn archive_weather(&mut self, received: Us, digest: &str, payload: &Value) -> Result<()> {
        let value = if self.persistent {
            payload.to_string()
        } else {
            String::new()
        };
        self.execute(
            "INSERT OR IGNORE INTO weather VALUES(?,?,?)",
            &[&ms(received).to_string(), digest, &value],
        )?;
        Ok(())
    }

    /// Freeze one issue per UTC hour, retaining its actual issue time.
    pub fn remember_long(
        &mut self,
        signature: &str,
        issue: Us,
        rows: &[(Us, Value)],
    ) -> Result<()> {
        let issued = ms(issue);
        self.atomic(|s| {
            for (time, data) in rows {
                let target = ms(*time);
                if target <= issued || target > issued + 48 * 3600000 {
                    continue;
                }
                let mut data = data.clone();
                let obj = data.as_object_mut().ok_or_else(malformed)?;
                obj.entry("response_version").or_insert(json!(1));
                obj.insert("issued_ms".into(), json!(issued));
                let payload = data.to_string();
                if payload.len() > 262144 {
                    return Err(Error::port("PV snapshot exceeds 256 KiB"));
                }
                s.execute(
                    "INSERT OR IGNORE INTO longforecasts VALUES(?,?,?,?)",
                    &[
                        signature,
                        &target.to_string(),
                        &ms(floor(issue, HOUR)).to_string(),
                        &payload,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Attach initial observations independently for the plant and reference.
    pub fn resolve(&mut self, signature: &str, observed: &Observations, now: Us) -> Result<()> {
        let updated = ms(now);
        self.atomic(|s| {
            let mut changed = BTreeSet::new();
            for (&time, r) in observed {
                if ms(time) + 900000 > updated {
                    continue;
                }
                let Some(available) = r.available.map(ms).filter(|a| *a <= updated) else {
                    continue;
                };
                let actual = param(r.actual);
                let reference = param(r.reference);
                if actual.is_empty() && reference.is_empty() {
                    continue;
                }
                // The first complete reference fixes the training label and
                // replaces any preliminary whole-plant value from an earlier run.
                let resolved = s.execute(
                    "UPDATE forecasts SET
                     actual_w=CASE WHEN reference_actual_w IS NULL AND ?2<>''
                                   THEN NULLIF(?1,'') ELSE COALESCE(actual_w,NULLIF(?1,'')) END,
                     available_ms=CASE WHEN reference_actual_w IS NULL AND ?2<>''
                                       THEN ?3 ELSE available_ms END,
                     reference_actual_w=COALESCE(reference_actual_w,NULLIF(?2,'')),updated_ms=?4
                     WHERE signature=?5 AND target_ms=?6
                     AND ((actual_w IS NULL AND ?1<>'') OR (reference_actual_w IS NULL AND ?2<>''))
                     RETURNING stage",
                    &[
                        &actual,
                        &reference,
                        &available.to_string(),
                        &updated.to_string(),
                        signature,
                        &ms(time).to_string(),
                    ],
                )?;
                if !resolved.is_empty() {
                    changed.insert(floor(time, DAY));
                }
            }
            s.refresh_accuracy(signature, changed)
        })
    }

    // Replace changed days inside the label transaction. A later reference
    // can revise or even withdraw an earlier provisional plant observation.
    // Learning revisits up to 30 days, raw retention is at least 31 days.
    fn refresh_accuracy(&mut self, signature: &str, days: BTreeSet<Us>) -> Result<()> {
        if days.is_empty() {
            return Ok(());
        }
        for day in days {
            let start = ms(day).to_string();
            self.execute(
                "DELETE FROM accuracy WHERE signature=? AND day_ms=?",
                &[signature, &start],
            )?;
            self.execute(
                SUMMARIZE_DAY,
                &[signature, &start, &ms(day + DAY).to_string()],
            )?;
        }
        Ok(())
    }

    // All payload queries are paged. Limit accumulated decoded data for callers
    // requesting a full window, and never materialize the long archive at once.
    fn scan(
        &mut self,
        sql: &str,
        params: &[&str],
        limit: usize,
        mut visit: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let mut offset = 0;
        let mut bytes = 0usize;
        while offset < limit {
            let count = (limit - offset).min(128);
            let mut args = params.to_vec();
            let page = count.to_string();
            let skip = offset.to_string();
            args.extend([page.as_str(), skip.as_str()]);
            let rows = self.execute(&format!("{sql} LIMIT ? OFFSET ?"), &args)?;
            for row in &rows {
                let [target, issued, data, extra @ ..] = row.as_slice() else {
                    return Err(malformed());
                };
                bytes += text(data)?.len();
                if bytes > 64 * 1024 * 1024 {
                    return Err(Error::port("PV read exceeds 64 MiB"));
                }
                let mut item = payload(data)?;
                item["target_ms"] = json!(integer(target)?);
                item["issue_ms"] = json!(integer(issued)?);
                if let [actual] = extra {
                    item["actual_w"] = json!(number(actual)?);
                } else if let [lead, id, actual, reference, available, updated] = extra {
                    item["lead_minutes"] = json!(number(lead)?);
                    item["id"] = json!(integer(id)?);
                    item["actual_w"] = json!(number(actual)?);
                    item["reference_actual_w"] = json!(number(reference)?);
                    item["available_ms"] = if matches!(available, SqlValue::Null) {
                        Value::Null
                    } else {
                        json!(integer(available)?)
                    };
                    item["updated_ms"] = json!(integer(updated)?);
                }
                visit(item)?;
            }
            offset += rows.len();
            if rows.len() < count {
                break;
            }
        }
        Ok(())
    }

    /// Stream frozen long snapshots in target and issue order. Each keyset
    /// page holds at most 128 × 256 KiB of payload, decoded one row at a time.
    pub fn iter_long_rows(
        &mut self,
        signature: &str,
        start: Us,
        end: Us,
        mut visit: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let mut after = (ms(start), i64::MIN);
        loop {
            let rows = self.execute(
                "SELECT target_ms,issue_ms,CASE WHEN length(CAST(payload AS BLOB))<=262144 THEN payload END
                 FROM longforecasts WHERE signature=? AND (target_ms,issue_ms)>(?,?)
                 AND target_ms<? ORDER BY target_ms,issue_ms LIMIT 128",
                &[
                    signature,
                    &after.0.to_string(),
                    &after.1.to_string(),
                    &ms(end).to_string(),
                ],
            )?;
            for row in &rows {
                let [target, issued, data] = row.as_slice() else {
                    return Err(malformed());
                };
                let key = (integer(target)?, integer(issued)?);
                if key <= after {
                    return Err(malformed());
                }
                after = key;
                let mut item = payload(data)?;
                item["signature"] = json!(signature);
                item["target_ms"] = json!(key.0);
                item["issue_ms"] = json!(key.1);
                item["payload"] = Value::Null;
                if item["members"]
                    .as_object()
                    .is_some_and(|m| m.len() > 32 || m.keys().any(|k| k.len() > 128))
                {
                    return Err(malformed());
                }
                visit(item)?;
            }
            if rows.len() < 128 {
                return Ok(());
            }
        }
    }

    /// Frozen physical baselines by UTC target.
    pub fn baselines(
        &mut self,
        signature: &str,
        start: Us,
        end: Us,
    ) -> Result<BTreeMap<Us, Value>> {
        let mut result = BTreeMap::new();
        self.scan(
            "SELECT target_ms,issue_ms,CASE WHEN length(payload)<=262144 THEN payload END
             FROM baselines
             WHERE signature=?
             AND target_ms>=?
             AND target_ms<?
             AND issue_ms<=target_ms
             ORDER BY target_ms",
            &[signature, &ms(start).to_string(), &ms(end).to_string()],
            40000,
            |mut row| {
                let time = instant(row["target_ms"].as_i64().ok_or_else(malformed)?)?;
                let obj = row.as_object_mut().ok_or_else(malformed)?;
                obj.remove("target_ms");
                obj.remove("issue_ms");
                result.insert(time, row);
                Ok(())
            },
        )?;
        Ok(result)
    }

    /// Public current curve.
    pub fn latest(&mut self, start_ms: i64) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        self.scan(
            "SELECT target_ms,issue_ms,CASE WHEN length(payload)<=262144 THEN payload END
             FROM latest
             WHERE target_ms>=?
             ORDER BY target_ms",
            &[&start_ms.to_string()],
            1600,
            |row| {
                out.push(row);
                Ok(())
            },
        )?;
        Ok(out)
    }

    fn forecasts(&mut self, filter: &str, args: &[&str], limit: usize) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        self.scan(
            &format!(
                "SELECT target_ms,issue_ms,CASE WHEN length(payload)<=262144 THEN payload END,
                 lead_minutes,id,actual_w,reference_actual_w,available_ms,updated_ms
                 FROM forecasts
                 WHERE signature=? {filter}"
            ),
            args,
            limit,
            |mut row| {
                row["payload"] = Value::Null;
                out.push(row);
                Ok(())
            },
        )?;
        Ok(out)
    }

    /// Matched rows ordered for public pagination.
    pub fn comparisons(
        &mut self,
        sig: &str,
        start_ms: i64,
        end_ms: i64,
        limit: usize,
        since_ms: i64,
    ) -> Result<Vec<Value>> {
        self.forecasts(
            "AND target_ms>=?
             AND target_ms<?
             AND updated_ms>=?
             AND (actual_w IS NOT NULL OR reference_actual_w IS NOT NULL)
             ORDER BY updated_ms,id",
            &[
                sig,
                &start_ms.to_string(),
                &end_ms.to_string(),
                &since_ms.to_string(),
            ],
            limit.min(40000),
        )
    }

    /// Complete short validation window.
    pub fn validation_rows(&mut self, sig: &str, start: Us, end: Us) -> Result<Vec<Value>> {
        let mut rows = self.forecasts(
            "AND target_ms>=? AND target_ms<? ORDER BY target_ms,issue_ms",
            &[sig, &ms(start).to_string(), &ms(end).to_string()],
            40000,
        )?;
        for row in &mut rows {
            let map = row.as_object_mut().ok_or_else(malformed)?;
            for k in [
                "id",
                "actual_w",
                "reference_actual_w",
                "available_ms",
                "updated_ms",
            ] {
                map.remove(k);
            }
        }
        Ok(rows)
    }

    /// The scalar fields needed for diagnostics, independent of export pagination.
    pub fn metric_rows(&mut self, sig: &str, start: Us, end: Us) -> Result<Vec<Value>> {
        let rows = self.execute(
            "SELECT target_ms,lead_minutes,actual_w,reference_actual_w,
             COALESCE(json_extract(payload,'$.algorithm_version'),1),
             json_extract(payload,'$.plant_raw_w'),json_extract(payload,'$.plant_calibrated_w'),
             json_extract(payload,'$.plant_local_w'),json_extract(payload,'$.plant_adaptive_w'),
             json_extract(payload,'$.reference_raw_w'),json_extract(payload,'$.reference_calibrated_w'),
             json_extract(payload,'$.reference_local_w'),json_extract(payload,'$.reference_adaptive_w')
             FROM forecasts WHERE signature=? AND target_ms>=? AND target_ms<?
             AND (actual_w IS NOT NULL OR reference_actual_w IS NOT NULL)
             ORDER BY target_ms,issue_ms LIMIT 40001",
            &[sig, &ms(start).to_string(), &ms(end).to_string()],
        )?;
        if rows.len() > 40000 {
            return Err(Error::port("Excessive PV metric window"));
        }
        rows.iter()
            .map(|row| {
                let [target, lead, actual, reference, version, powers @ ..] = row.as_slice() else {
                    return Err(malformed());
                };
                let mut item = json!({
                    "target_ms": integer(target)?,
                    "lead_minutes": number(lead)?,
                    "actual_w": number(actual)?,
                    "reference_actual_w": number(reference)?,
                    "algorithm_version": integer(version)?
                });
                for (key, col) in [
                    "plant_raw_w",
                    "plant_calibrated_w",
                    "plant_local_w",
                    "plant_adaptive_w",
                    "reference_raw_w",
                    "reference_calibrated_w",
                    "reference_local_w",
                    "reference_adaptive_w",
                ]
                .iter()
                .zip(powers)
                {
                    item[*key] = json!(number(col)?);
                }
                Ok(item)
            })
            .collect()
    }

    /// Extract issued training features and independently available labels.
    pub fn training(&mut self, sig: &str, cutoff: Us, days: i64) -> Result<Vec<TrendSample>> {
        let end = ms(cutoff);
        let rows = self.forecasts(
            "AND issue_ms>=? AND available_ms<=? ORDER BY issue_ms,target_ms",
            &[
                sig,
                &(end.saturating_sub(days.saturating_mul(86400000))).to_string(),
                &end.to_string(),
            ],
            40000,
        )?;
        let mut samples = Vec::new();
        for r in rows {
            let features = &r["features"];
            let Some(sky) = r["reference_sky_w"].as_f64().filter(|x| *x != 0.) else {
                continue;
            };
            if features.is_null() {
                continue;
            }
            let time = |k: &str| instant(r[k].as_i64().ok_or_else(malformed)?);
            let power = |k: &str| r[k].as_f64().ok_or_else(malformed);
            samples.push(TrendSample {
                features: FEATURES.map(|k| features[k].as_f64().unwrap_or(f64::NAN)),
                feature_available_at: features["feature_available_at"]
                    .as_str()
                    .map(parse_instant)
                    .transpose()?,
                issue: time("issue_ms")?,
                time: time("target_ms")?,
                lead_minutes: power("lead_minutes")?,
                target_available_at: Some(time("available_ms")?),
                target_residual: (power("reference_actual_w")? - power("reference_calibrated_w")?)
                    / sky,
                reference_sky_w: sky,
            });
        }
        Ok(samples)
    }

    /// Compare only complete days of forecasts issued before midnight.
    pub fn daily_metrics(
        &mut self,
        sig: &str,
        start: Us,
        end: Us,
        zone: &Zone,
    ) -> Result<Vec<Value>> {
        let mut days = BTreeMap::new();
        self.scan("SELECT b.target_ms,b.issue_ms,CASE WHEN length(b.payload)<=262144 THEN b.payload END,(SELECT MAX(actual_w)
             FROM forecasts f
             WHERE f.signature=b.signature
             AND f.target_ms=b.target_ms)
             FROM baselines b
             WHERE signature=?
             AND target_ms>=?
             AND target_ms<?
             ORDER BY target_ms",&[sig, &ms(start).to_string(), &ms(end).to_string()],40000,|r|{
            let time=instant(r["target_ms"].as_i64().ok_or_else(malformed)?)?;
            days.entry(zone.normalize(time)?).or_insert_with(Vec::new).push(r);
            Ok(())
        })?;
        let mut result = Vec::new();
        for (left, part) in days {
            let right = zone.add_days(left, 1)?;
            let expected = (right - left) / QUARTER;
            let observed = part.iter().filter(|r| r["actual_w"].is_number()).count();
            let complete = right <= end
                && part.len() as i64 == expected
                && observed == part.len()
                && part
                    .iter()
                    .all(|r| r["issue_ms"].as_i64().is_some_and(|t| t < ms(left)));
            let mut value = json!({
                "day": zone.date_text(left),
                "complete": complete,
                "slots": part.len(),
                "expected_slots": expected,
                "observed_slots": observed
            });
            for method in ["actual", "raw", "calibrated", "local", "adaptive"] {
                let key = if method == "actual" {
                    "actual_w".to_owned()
                } else {
                    format!("plant_{method}_w")
                };
                value[format!("{method}_kwh")] = json!(if complete {
                    part.iter()
                        .map(|r| r[&key].as_f64())
                        .sum::<Option<f64>>()
                        .map(|sum| sum * 0.25 / 1000.)
                } else {
                    None
                });
            }
            result.push(value)
        }
        Ok(result)
    }

    /// Prune private records only, retaining the autoincrement sequence.
    pub fn prune(&mut self, cutoff: Us, days: i64) -> Result<()> {
        self.prune_history(cutoff, days, None)
    }

    pub(crate) fn prune_history(
        &mut self,
        cutoff: Us,
        days: i64,
        active: Option<(&str, Us)>,
    ) -> Result<()> {
        let oldest = ms(cutoff).saturating_sub(days.saturating_mul(86400000));
        self.atomic(|s| {
            s.execute(
                "DELETE FROM accuracy WHERE day_ms<?",
                &[&accuracy_start(cutoff).to_string()],
            )?;
            // An inactive signature can have a longer window. Keep up to
            // 30 days plus a partial local day and a clock change for it.
            let mut long_start = oldest;
            if let Some((signature, start)) = active {
                s.execute(
                    "DELETE FROM longforecasts WHERE signature=? AND target_ms<?",
                    &[signature, &ms(start).to_string()],
                )?;
                long_start = oldest.max(ms(cutoff - 32 * DAY)).min(ms(start));
            }
            for table in TABLES {
                let key = match table {
                    "metadata" => continue,
                    "samples" => "time_ms",
                    "weather" => "issue_ms",
                    _ => "target_ms",
                };
                let keep_from = if table == "longforecasts" {
                    long_start
                } else if table == "forecasts" && days > 0 {
                    // A late observation rebuilds a whole UTC day's summary.
                    // Keep the entire boundary day until it can be removed intact.
                    crate::time::floor_div(oldest, 86400000).saturating_mul(86400000)
                } else {
                    oldest
                };
                s.execute(
                    &format!("DELETE FROM {table} WHERE {key}<?"),
                    &[&keep_from.to_string()],
                )?;
            }
            Ok(())
        })
    }
}
