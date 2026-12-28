//! Persistence, maintenance and administrator requests of `server/eos.py`.

use eos_cache::coreabc::Registry;
use eos_cache::filestore::{CacheFileStore, cache_clear, cache_load, cache_save};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::measurement::Measurement;
use eos_data::{DataError, Result};
use eos_http::app::{HandlerResult, Reply};
use eos_http::problem::{EosProblem, Exception, Raised};
use eos_prediction::Prediction;
use eos_pydantic::value::{Dict, Value};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

/// The stores for one configuration, borrowed for an operation on the owner thread.
pub struct Stores<'a> {
    /// Cache shared with provider calls and the EMS.
    pub cache: &'a Registry,
    /// The active measuring channels and their histories.
    pub measurement: &'a mut Measurement,
    /// The complete registry including disabled providers.
    pub prediction: &'a mut Prediction,
    /// Filesystem rooted at the process working directory.
    pub fs: &'a Fs,
    /// Configured general data directory for the file fallback.
    pub folder: Option<&'a PyPath>,
}

/// The routes take no input from the client, so only Wattwerk can fail.
fn error(title: &str, error: DataError) -> Raised {
    let detail = error.py_str();
    let mut problem = EosProblem::new(500, title, &detail);
    // The cause goes to the log: the reason a measurement file was not written.
    let reason = error.cause.as_deref().unwrap_or(&detail);
    problem.cause = Some(Exception::new(&error.class, reason));
    problem.into()
}

/// The answer to a client if the measurements were not saved. The reason may name a path
/// of the server and stays in the log.
fn not_saved(reason: Option<&DataError>) -> DataError {
    let error = DataError::runtime("The measurements could not be saved, see the log.");
    match reason {
        Some(reason) => error.caused_by(reason),
        None => error,
    }
}

impl Stores<'_> {
    /// `load_eos_state` loads the cache first.
    ///
    /// # Errors
    ///
    /// Propagates a load failure without calling the subsequent stores.
    /// A measurement file that can neither be read nor renamed is one: the next save would
    /// replace it.
    pub fn load(&mut self) -> Result<()> {
        cache_load(self.cache).map_err(DataError::from_core)?;
        let loaded = self.measurement.load(self.fs, self.folder)?;
        if !loaded
            && !self.measurement.sequence.db_enabled()
            && let Some(folder) = self.folder
            && self.fs.exists(&folder.join("measurement.json"))?
        {
            return Err(DataError::runtime(
                "Cannot load measurement.json. Preserve or repair the snapshot before starting Wattwerk.",
            ));
        }
        self.prediction.load()?;
        Ok(())
    }

    /// The periodic `save_measurements` job. Every SQLite batch is durable when its
    /// transaction ends, so there is nothing to flush.
    ///
    /// # Errors
    ///
    /// Propagates the first failed write.
    pub fn save_measurements(&mut self) -> Result<()> {
        self.measurement.save(self.fs, self.folder)?;
        Ok(())
    }

    /// The periodic `save_predictions` job.
    ///
    /// # Errors
    ///
    /// Propagates the first failed write.
    pub fn save_predictions(&mut self) -> Result<()> {
        self.prediction.save()?;
        Ok(())
    }

    /// The index of the cache files, the last part of `save_eos_state`.
    ///
    /// # Errors
    ///
    /// Propagates a failure of the cache index.
    pub fn save_cache(&mut self) -> Result<()> {
        cache_save(self.cache).map_err(DataError::from_core)?;
        Ok(())
    }

    /// The periodic `compact_eos_database` job, including expired records.
    ///
    /// # Errors
    ///
    /// Propagates the first compaction or vacuum failure.
    pub fn compact(&mut self) -> Result<()> {
        self.prediction.db_compact()?;
        self.measurement.sequence.db_compact(None)?;
        self.prediction.db_vacuum()?;
        self.measurement.sequence.db_vacuum(None, None)?;
        Ok(())
    }

    fn database(&mut self, operation: &str) -> Result<Value> {
        match operation {
            "save" => {
                // The explicit REST save uses the opposite order from the timer.
                let database = self.measurement.sequence.db_enabled();
                match self.measurement.save(self.fs, self.folder) {
                    Ok(true) => (),
                    Ok(false) => return Err(not_saved(None)),
                    Err(e) if database => return Err(e),
                    Err(e) => return Err(not_saved(Some(&e))),
                }
                self.prediction.save()?;
            }
            "vacuum" => {
                self.measurement.sequence.db_vacuum(None, None)?;
                self.prediction.db_vacuum()?;
            }
            _ => (),
        }
        let sequence = &mut self.measurement.sequence;
        Ok(Value::Dict(Dict::from_str_pairs(vec![
            (sequence.db_namespace().to_owned(), sequence.db_get_stats()?),
            ("Prediction".into(), self.prediction.db_get_stats()?),
        ])))
    }

    /// Serve the cache and database operations by the endpoint name in `eosroutes`.
    ///
    /// # Errors
    ///
    /// A failed action returns the corresponding EOS problem with its cause.
    pub fn handle(&mut self, name: &str) -> HandlerResult {
        let cache_error = |title| move |e| error(title, DataError::from_core(e));
        let current = || CacheFileStore::new(self.cache)?.current_store();
        let data = match name {
            "fastapi_admin_cache_get" => {
                current().map_err(cache_error("Error on cache data retrieval"))?
            }
            "fastapi_admin_cache_clear_post" | "fastapi_admin_cache_clear_expired_post" => {
                let all = name == "fastapi_admin_cache_clear_post";
                let title = if all {
                    "Error on cache clear"
                } else {
                    "Error on cache clear expired"
                };
                cache_clear(self.cache, all)
                    .and_then(|()| current())
                    .map_err(cache_error(title))?
            }
            "fastapi_admin_cache_save_post" => {
                cache_save(self.cache).map_err(cache_error("Error on cache save"))?
            }
            "fastapi_admin_cache_load_post" => {
                cache_load(self.cache).map_err(cache_error("Error on cache load"))?
            }
            "fastapi_admin_database_stats_get" => self
                .database("stats")
                .map_err(|e| error("Error on database statistic retrieval", e))?,
            "fastapi_admin_database_save_post" => self
                .database("save")
                .map_err(|e| error("Error on database save", e))?,
            "fastapi_admin_database_vacuum_post" => self
                .database("vacuum")
                .map_err(|e| error("Error on database vacuum", e))?,
            _ => return Err(Raised::other("KeyError", name)),
        };
        Ok(Reply::Content(data))
    }
}

/// `to_datetime(value, as_string=True)`. An absent EMS time means now.
///
/// # Errors
///
/// Returns a clock or time-zone conversion failure.
pub fn timestamp(date: Option<&DateTime>) -> Result<String> {
    let input = date.cloned().map_or(Input::None, Input::DateTime);
    match to_datetime(&input, &Input::Bool(true), &Input::None, false, false)? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(DataError::runtime("Expected a timestamp string")),
    }
}

/// `fastapi_health_get` with the startup timestamp retained across requests. The last run is
/// `null` before the first one.
///
/// # Errors
///
/// Propagates a clock or time-zone conversion failure.
pub fn health(
    pid: u32,
    started: &str,
    version: &str,
    start: Option<&DateTime>,
    last: Option<&DateTime>,
) -> HandlerResult {
    let date = |dt| {
        timestamp(dt)
            .map(Value::from)
            .map_err(|e| Raised::other(&e.class, &e.py_str()))
    };
    let ems = Dict::from_str_pairs(vec![
        ("start_datetime".into(), date(start)?),
        (
            "last_run_datetime".into(),
            last.map_or(Ok(Value::None), |last| date(Some(last)))?,
        ),
    ]);
    Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![
        ("status".into(), Value::from("alive")),
        ("pid".into(), Value::from(i64::from(pid))),
        ("started_at".into(), Value::from(started)),
        ("version".into(), Value::from(version)),
        ("energy-management".into(), Value::Dict(ems)),
    ]))))
}

/// Keep the process identity and start time fixed.
pub fn probe(
    times: eos_ems::RunTimes,
    started: String,
    version: String,
    pins: Option<eos_http::parity::Pins>,
    interval: impl Fn() -> i64 + Send + Sync + 'static,
) -> crate::worker::Probe {
    let live = times.clone();
    probe_with_completion(times, started, version, pins, interval, move || {
        live.snapshot().1
    })
}

/// Keep the current slot live, but report a completed run only when its
/// documents can be read. Clients use this timestamp to invalidate old plans.
pub(crate) fn probe_with_completion(
    times: eos_ems::RunTimes,
    started: String,
    version: String,
    pins: Option<eos_http::parity::Pins>,
    interval: impl Fn() -> i64 + Send + Sync + 'static,
    completed: impl Fn() -> Option<DateTime> + Send + Sync + 'static,
) -> crate::worker::Probe {
    std::sync::Arc::new(move || {
        let reply = || {
            let last = completed();
            let (start, _) = times
                .first_slot(interval())
                .map_err(|_| Raised::other("RuntimeError", "Cannot initialize the EMS slot"))?;
            health(
                std::process::id(),
                &started,
                &version,
                Some(&start),
                last.as_ref(),
            )
        };
        match &pins {
            Some(pins) => eos_time::context::with_context(pins.context(), reply),
            None => reply(),
        }
    })
}
