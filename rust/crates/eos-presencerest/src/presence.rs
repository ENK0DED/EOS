//! `server/rest/presence.py` and the live data bindings of `prediction/presence.py`.

use std::{
    cell::RefCell,
    os::unix::ffi::OsStrExt,
    rc::Rc,
    sync::{Arc, Mutex},
};

use eos_commonsettings::runtime;
use eos_config::{base::attr, config::ConfigEos};
use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::pydantic::{model_dump, uuid4};
use eos_data::{
    DataError, Result as DataResult, presence::PresenceReader, timestamp::datetime_utc,
};
use eos_http::{
    params::Arguments,
    problem::{EosProblem, Raised},
};
use eos_numeric::PyException;
use eos_prediction::{Prediction, Update};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_thermal::{
    Error,
    presencehistory::{
        HistorySource, PROVIDER_ID, PresenceHistory, PresenceHistoryInputs, PresenceSettings,
    },
    thermalabsences::{AbsenceStore, StoreIo},
};
use eos_time::{
    context::now_us,
    datetime::{DateTime, convert},
    tz::{Tz, timezone},
};
use sha2::{Digest, Sha256};

use crate::{State, argument, dump, text};

fn data_error(e: Error) -> DataError {
    DataError::new(e.class_name(), e.to_string())
}

fn unexpected(e: Error) -> Raised {
    Raised::other(e.class_name(), &e.to_string())
}

fn invalid(e: Error) -> Raised {
    match e {
        Error::Value(_) | Error::Validation(_) => {
            EosProblem::new(422, "Invalid absence", &e.to_string()).into()
        }
        _ => unexpected(e),
    }
}

fn store_io(config: &ConfigEos) -> StoreIo {
    let log = config.scoped(|| runtime::current().log.clone());
    StoreIo {
        uuid4: Box::new(|| {
            u128::from_str_radix(&uuid4().replace('-', ""), 16)
                .unwrap_or_default()
                .to_be_bytes()
        }),
        log_error: Box::new(move |message| log.log("ERROR", message)),
    }
}

fn fixture_io(config: &ConfigEos) -> StoreIo {
    let mut counter = 0u64;
    StoreIo {
        uuid4: Box::new(move || {
            counter = counter.wrapping_add(1);
            let digest = Sha256::digest(format!("eos-parity/absence/{counter}"));
            let mut id = [0; 16];
            id.copy_from_slice(&digest[..16]);
            id[6] = (id[6] & 15) | 64;
            id[8] = (id[8] & 63) | 128;
            id
        }),
        ..store_io(config)
    }
}

/// Inputs are rebuilt on every update. PresenceHistory itself retains the folder,
/// zone and history length from the first call to absence_store.
struct Settings {
    presence: PresenceSettings,
    zone: Value,
    fs: Fs,
    folder: PyPath,
}

impl Settings {
    fn new(config: &ConfigEos) -> DataResult<Self> {
        let section = config
            .section("presence")
            .ok_or_else(|| DataError::value("Missing presence settings"))?;
        let data = model_dump(section, &Default::default()).map_err(DataError::from_core)?;
        let folder = config
            .get_nested_value("general/data_folder_path")
            .map_err(DataError::from_model)?;
        Ok(Self {
            presence: PresenceSettings::validate(&data).map_err(data_error)?,
            zone: config
                .get_nested_value("general/timezone")
                .map_err(DataError::from_model)?,
            fs: Fs::new(config.cwd()),
            folder: PyPath::new(config.cwd().join(folder.str()).as_os_str().as_bytes()),
        })
    }

    fn inputs<'a, Reader: HistorySource + ?Sized>(
        &'a self,
        start: &'a DateTime,
        hours: Option<i64>,
        samples: &'a Reader,
        io: &'a dyn Fn() -> StoreIo,
    ) -> PresenceHistoryInputs<'a, Reader> {
        PresenceHistoryInputs {
            settings: &self.presence,
            timezone: self.zone.as_str_like(),
            ems_start_datetime: start,
            hours: hours.map(|v| v as f64),
            get_samples: samples,
            fs: &self.fs,
            data_folder: &self.folder,
            store_io: io,
        }
    }
}

fn open<'a>(
    config: &ConfigEos,
    history: &'a mut PresenceHistory,
    io: &dyn Fn() -> StoreIo,
) -> DataResult<&'a AbsenceStore> {
    if history.opened_store().is_none() {
        let settings = Settings::new(config)?;
        let now = datetime_utc(now_us())?;
        history
            .absence_store(&settings.inputs(
                &now,
                None,
                &|_: &str, _: &DateTime, _: &DateTime| Ok(&[][..]),
                io,
            ))
            .map_err(data_error)?;
    }
    history
        .opened_store()
        .ok_or_else(|| DataError::runtime("Missing absence store"))
}

/// The stored absences with the running and the next one at `now`, as `GET
/// /v1/thermal/absences` answers them.
///
/// # Errors
/// An unreadable absence file or an invalid time zone.
pub fn absence_summary(
    config: &ConfigEos,
    history: &Mutex<PresenceHistory>,
    now: &DateTime,
) -> DataResult<Value> {
    let mut history = history
        .lock()
        .map_err(|_| DataError::runtime("Presence history unavailable"))?;
    open(config, &mut history, &|| store_io(config))?
        .summary(Some(now))
        .map_err(data_error)
}

/// In the offline replay worker only, open the store with the per-process UUID
/// sequence specified by parity/rest/harness.py before any other consumer opens it.
pub fn open_fixture_store(config: &ConfigEos, history: &Mutex<PresenceHistory>) -> DataResult<()> {
    let mut history = history
        .lock()
        .map_err(|_| DataError::runtime("Presence history unavailable"))?;
    open(config, &mut history, &|| fixture_io(config)).map(drop)
}

/// Register the real PresenceHistory on the caller's registry, sharing the EMS
/// corrections, store and last publication time.
pub fn register(
    prediction: &mut Prediction,
    history: Arc<Mutex<PresenceHistory>>,
) -> DataResult<()> {
    register_with_status(prediction, history).map(drop)
}

/// Evidence from the most recent complete, all-zone provider update.
#[derive(Clone, Default)]
pub struct PresenceFit {
    /// Settings generation of the observed zones.
    pub generation: u64,
    /// Minimum observed whole-day equivalents across configured zones.
    pub support_days: Option<f64>,
    /// Historical probabilities were available on the latest complete update.
    pub has_baseline: bool,
    /// Last update yielding historical probabilities for every zone.
    pub trained_at: Option<String>,
    /// Areas without a valid measured reading in the entire history window.
    pub missing_areas: Vec<String>,
    /// Areas with readings but no baseline or too few supported days.
    pub insufficient_areas: Vec<String>,
    /// Areas with history but an invalid or stale latest reading.
    pub stale_areas: Vec<String>,
    /// The latest attempted update failed.
    pub failed: bool,
}

/// Retain aggregate evidence without exposing any individual presence readings.
pub fn register_with_status(
    prediction: &mut Prediction,
    history: Arc<Mutex<PresenceHistory>>,
) -> DataResult<Rc<RefCell<PresenceFit>>> {
    let shared = Rc::new(RefCell::new(PresenceFit::default()));
    let report = shared.clone();
    prediction.set_updater(PROVIDER_ID, move |u| {
        let mut fit = report.borrow_mut();
        let generation = u.inputs.config.settings_generation();
        if fit.generation != generation {
            *fit = PresenceFit {
                generation,
                ..Default::default()
            };
        }
        let result = update(u, &history, &mut fit);
        fit.failed = result.is_err();
        result
    })?;
    Ok(shared)
}

fn update(
    u: &mut Update<'_, '_>,
    history: &Mutex<PresenceHistory>,
    fit: &mut PresenceFit,
) -> DataResult<()> {
    let config = u.inputs.config;
    let settings = Settings::new(config)?;
    // A lazy EMS start rounds down from now and therefore cannot advance
    // max(now, ems_start). Explicit future starts still move the first slot.
    let fallback;
    let start = match u.inputs.start {
        Some(start) => start,
        None => {
            fallback = datetime_utc(now_us())?;
            &fallback
        }
    };
    let measurement = RefCell::new(&mut *u.inputs.measurement);
    let failure = RefCell::new(None);
    let failed = |error: DataError| {
        let message = error.py_str();
        failure.replace(Some(error));
        // A later area's channel error can be known before earlier areas
        // publish. Restore its original class only if it wins in that order.
        Error::Other {
            class: "DataError",
            message,
        }
    };
    let samples = PresenceReader {
        store: &measurement,
        error: &failed,
    };
    let io = || store_io(config);
    let inputs = settings.inputs(start, u.window.hours, &samples, &io);
    let mut history = history
        .lock()
        .map_err(|_| DataError::runtime("Presence history unavailable"))?;
    let mut support: Option<f64> = None;
    let mut baseline = true;
    let result = history.update_with_diagnostics(&inputs, &mut |at, fields| {
        for (key, value) in &fields {
            if key.starts_with("presence_support_days_")
                && let Value::Float(days) = value
            {
                support = Some(support.map_or(*days, |n| eos_numeric::py::min(n, *days)));
            }
            if key.starts_with("presence_baseline_") && matches!(value, Value::None) {
                baseline = false;
            }
        }
        u.base.sequence.update_value(at, fields).map_err(failed)
    });
    u.base.update_datetime.clone_from(&history.update_datetime);
    let diagnostics = result.map_err(|e| match e {
        Error::Other {
            class: "DataError", ..
        } => failure.into_inner().unwrap_or_else(|| data_error(e)),
        _ => data_error(e),
    })?;
    fit.missing_areas.clear();
    fit.insufficient_areas.clear();
    fit.stale_areas.clear();
    for (area, evidence) in diagnostics {
        if !evidence.has_valid {
            fit.missing_areas.push(area);
            continue;
        }
        if evidence.insufficient {
            fit.insufficient_areas.push(area.clone());
        }
        if !evidence.fresh {
            fit.stale_areas.push(area);
        }
    }
    fit.support_days = support;
    fit.has_baseline = support.is_some() && baseline;
    if fit.has_baseline {
        fit.trained_at = history
            .update_datetime
            .as_ref()
            .and_then(|at| at.isoformat('T').ok());
    }
    Ok(())
}

// AbsenceStore keeps its original zone private. Read its public summary once per
// mutation so even a revoked (removed) record uses that zone after reconfiguration.
fn store_zone(store: &AbsenceStore) -> Result<Tz, Raised> {
    let summary = store.summary(None).map_err(unexpected)?;
    let name = attr(&summary, "timezone")
        .and_then(Value::as_str_like)
        .ok_or_else(|| Raised::other("AttributeError", "Missing store time zone"))?;
    timezone(name).map_err(|e| unexpected(e.into()))
}

fn local(record: &Value, zone: &Tz) -> Result<Value, Raised> {
    let Value::Dict(mut result) = dump(record)? else {
        return Err(Raised::other("TypeError", "Expected an absence record"));
    };
    for key in ["start", "end"] {
        if let Some(dt) = attr(record, key).and_then(as_datetime) {
            let time = convert(zone, dt, false)
                .and_then(|dt| dt.isoformat('T'))
                .map_err(|e| unexpected(e.into()))?;
            result.insert(Value::from(key), Value::Str(time));
        }
    }
    Ok(Value::Dict(result))
}

pub(crate) fn handle(endpoint: &str, args: &Arguments, state: &State<'_>) -> Result<Value, Raised> {
    let unavailable = || {
        EosProblem::new(
            503,
            "Presence provider unavailable",
            "Presence provider is not available",
        )
    };
    let mut history = state
        .presence
        .ok_or_else(unavailable)?
        .lock()
        .map_err(|_| unavailable())?;
    let store = open(state.config, &mut history, &|| store_io(state.config))
        .map_err(|e| Raised::other(&e.class, &e.message))?;
    let record = match endpoint {
        "get_absences" => return store.summary(None).map_err(unexpected),
        "post_absence" => store.add(argument(args, "body")?, None).map_err(invalid)?,
        "put_absence" => store
            .replace(text(args, "ident")?, argument(args, "body")?, None)
            .map_err(invalid)?,
        "delete_absence" => store
            .revoke(text(args, "ident")?, None)
            .map_err(unexpected)?
            .ok_or_else(|| EosProblem::new(404, "Absence not found", "Unknown absence"))?,
        "post_back" => {
            let ended = store.back_home(None).map_err(unexpected)?;
            let zone = store_zone(store)?;
            let records = ended
                .iter()
                .map(|r| local(r, &zone))
                .collect::<Result<_, _>>()?;
            return Ok(Value::Dict(Dict::from_str_pairs(vec![(
                "ended".into(),
                Value::List(records),
            )])));
        }
        _ => return Err(Raised::other("KeyError", endpoint)),
    };
    local(&record, &store_zone(store)?)
}
