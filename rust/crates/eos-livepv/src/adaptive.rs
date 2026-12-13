//! prediction/pvakkuadapt.py storage, channel configuration and measurement sync.
use crate::{fetch_cached, hours, request_cache, settings, start};
use eos_config::{config::ConfigEos, general::path_of};
use eos_data::{
    DataError, Result,
    measurement::Measurement,
    timestamp::{datetime_in, datetime_utc, instant_us},
};
use eos_loadfeed::support::{field, list, number, section};
use eos_measurement::energy::Quantity;
use eos_prediction::Update;
use eos_pvadapt::{
    error::Error,
    provider::{self, LiveInputs},
    settings::Config,
    store::{Sample, Store},
    time::{HOUR, SECOND, Us},
    weather,
};
use eos_pydantic::value::{Dict, Value};
use eos_time::context::now_us;
use std::{cell::RefCell, collections::BTreeSet, path::PathBuf, rc::Rc};

// _request_local_forecast is inherited from the local provider, including
// the decorator's dependency on akkudoktor rather than adaptive settings.
const PATHS: &[&str] = &[
    "general/latitude",
    "general/longitude",
    "prediction/hours",
    "prediction/historic_hours",
    "pvforecast/akkudoktor",
];

fn data_error(e: Error) -> DataError {
    DataError::new(e.class, e.message)
}

struct OpenArchive {
    output: PathBuf,
    backend: Option<String>,
    store: Rc<RefCell<Store>>,
}

/// The adaptive provider's archive, shared between its updater and REST calls.
#[derive(Clone, Default)]
pub struct Archive(Rc<RefCell<Option<OpenArchive>>>);

impl Archive {
    pub(super) fn store(&self, config: &ConfigEos) -> Result<Rc<RefCell<Store>>> {
        let general = settings(config, "general")?;
        let path = |name| {
            path_of(general.get(name))
                .map(|p| p.text)
                .ok_or_else(|| DataError::value("Missing adaptive PV output path"))
        };
        let output = config
            .cwd()
            .join(path("data_folder_path")?)
            .join(path("data_output_subpath")?);
        let backend = config
            .section("database")
            .and_then(|v| field(v, "provider").as_str_like());
        let mut current = self
            .0
            .try_borrow_mut()
            .map_err(|_| DataError::runtime("PV archive is busy"))?;
        if let Some(active) = &*current
            && active.output == output
            && active.backend.as_deref() == backend
        {
            return Ok(active.store.clone());
        }
        let path = if matches!(backend, None | Some("NoDB")) {
            None
        } else {
            let directory = output.join("adaptive-pv");
            std::fs::create_dir_all(&directory)
                .map_err(|_| DataError::runtime("Cannot create adaptive PV archive folder"))?;
            // Python reserves learning.sqlite3 for read-only legacy migration.
            let name = match backend {
                Some("LMDB") => "rust-lmdb.sqlite3",
                Some("SQLite") => "rust-sqlite.sqlite3",
                _ => return Err(DataError::value("Unknown adaptive PV storage provider")),
            };
            Some(directory.join(name))
        };
        let store = Rc::new(RefCell::new(
            Store::open(path.as_deref()).map_err(data_error)?,
        ));
        *current = Some(OpenArchive {
            output,
            backend: backend.map(str::to_owned),
            store: store.clone(),
        });
        Ok(store)
    }
}

/// _sample_keys includes individual planes even with whole-plant learning.
/// Only the active learning entities' curtailment flags require binary values.
#[derive(Default)]
pub(super) struct Keys<'a> {
    pub allowed: BTreeSet<&'a str>,
    pub flags: BTreeSet<&'a str>,
    power: BTreeSet<&'a str>,
}

impl<'a> Keys<'a> {
    pub fn new(config: &'a ConfigEos) -> Result<Self> {
        let pv = settings(config, "pvforecast")?;
        let adaptive = section(pv, "adaptive")?;
        let total = field(adaptive, "total_measurement_key").as_str_like();
        let mut keys = Self::default();
        for plane in list(section(pv, "planes")?) {
            keys.power
                .extend(field(plane, "measurement_key").as_str_like());
            let flag = field(plane, "curtailment_key").as_str_like();
            if total.is_none() {
                keys.flags.extend(flag);
            }
            keys.allowed.extend(flag);
            keys.allowed
                .extend(field(plane, "learning_guard_key").as_str_like());
        }
        keys.power.extend(total);
        keys.allowed.extend(&keys.power);
        let flag = field(adaptive, "total_curtailment_key").as_str_like();
        if total.is_some() {
            keys.flags.extend(flag);
        }
        keys.allowed.extend(flag);
        keys.allowed
            .extend(field(adaptive, "total_learning_guard_key").as_str_like());
        Ok(keys)
    }
}

fn channels(config: &ConfigEos, measurement: &Measurement, keys: &Keys<'_>) -> Result<Value> {
    let source = section(settings(config, "measurement")?, "channels")?;
    let mut channels = Dict::new();
    for &key in &keys.power {
        let channel = measurement.measurement_channel(key)?;
        if matches!(channel.quantity, Quantity::Temperature | Quantity::Presence) {
            return Err(DataError::value(format!(
                "Measurement channel {} does not represent power or energy.",
                Value::from(key).repr()
            )));
        }
        let model = field(source, key);
        let value = if matches!(model, Value::None) {
            // Legacy EMR channels are implicit cumulative kWh meters.
            Value::Dict(Dict::from_str_pairs(vec![
                ("quantity".into(), "cumulative_energy".into()),
                ("unit".into(), "kWh".into()),
                ("integration_method".into(), Value::None),
                (
                    "max_gap_seconds".into(),
                    channel
                        .max_gap_seconds
                        .clone()
                        .map_or(Value::None, Value::Int),
                ),
                ("interval_seconds".into(), Value::None),
                ("timestamp_reference".into(), Value::None),
            ]))
        } else {
            config
                .value_json_data(model)
                .map_err(DataError::from_model)?
        };
        channels.insert(key.into(), value);
    }
    Ok(Value::Dict(channels))
}

fn readings(measurement: &mut Measurement, keys: &Keys<'_>, issue: Us) -> Result<Vec<Sample>> {
    let mut samples = Vec::new();
    // Load only the three-hour database window. The numeric series alone
    // would lose explicit nulls, invalid readings and per-key quality.
    let start = datetime_utc(issue - 3 * HOUR)?;
    let end = datetime_utc(issue + SECOND)?;
    let sequence = &mut measurement.sequence;
    let (dates, _) = sequence.key_to_lists("date_time", Some(&start), Some(&end), false)?;
    for date in dates {
        let time = instant_us(&date)?;
        if !(issue - 3 * HOUR..=issue).contains(&time) {
            continue;
        }
        let Some(record) = sequence.get_by_datetime(&date, None)? else {
            continue;
        };
        let qualities = record.model().and_then(|m| m.get("sample_quality"));
        for &key in &keys.allowed {
            let Some(v) = record.configured_value(key) else {
                continue;
            };
            if samples.len() >= 250_000 {
                return Err(DataError::not_supported("Too many recent PV readings"));
            }
            let quality = qualities
                .and_then(|q| field(field(q, key), "status").as_str_like())
                .unwrap_or("measured");
            samples.push(Sample {
                key: key.into(),
                value: number(v),
                quality: quality.into(),
                time,
            });
        }
    }
    Ok(samples)
}

pub(super) fn update(
    u: &mut Update<'_, '_>,
    archive: &Archive,
    sky: &impl Fn(f64, f64) -> Result<[u8; 12]>,
) -> Result<()> {
    let config = u.inputs.config;
    let pv = settings(config, "pvforecast")?;
    let selected = section(pv, "provider")?.as_str_like();
    if !provider::enabled(selected) {
        return Ok(());
    }
    let general = settings(config, "general")?;
    let coordinate = |key| {
        general.get(key).and_then(number).ok_or_else(|| {
            DataError::value(
                "PVForecastAkkudoktorLocal needs general.latitude and general.longitude",
            )
        })
    };
    let (lat, lon) = (coordinate("latitude")?, coordinate("longitude")?);
    let timezone = u.base.sequence.settings.timezone.clone();
    let zone = timezone.as_deref().unwrap_or("UTC");
    let dump = |name| {
        config
            .value_json_data(section(pv, name)?)
            .map_err(DataError::from_model)
    };
    let planes = section(pv, "planes")?;
    if !(1..=64).contains(&list(planes).len()) {
        return Err(DataError::value(
            "Adaptive planes require distinct measurement keys.",
        ));
    }
    let keys = Keys::new(config)?;
    let channels = channels(config, u.inputs.measurement, &keys)?;
    let adaptive = Config::from_dumps(
        lat,
        lon,
        zone,
        &dump("adaptive")?,
        list(&dump("planes")?),
        &channels,
    )
    .map_err(data_error)?;
    let issue = now_us();
    let store = archive.store(config)?;
    let measurements = readings(u.inputs.measurement, &keys, issue)?;
    let horizon = hours(u)?;
    let input = LiveInputs {
        issue_us: issue,
        config: &adaptive,
        ems_start: instant_us(start(u)?)?,
        store: &store,
        measurements: &measurements,
    };
    let request = request_cache(u, PATHS);
    let stamp = provider::update_with(
        &mut u.base.sequence,
        &input,
        || {
            fetch_cached(request?, u.inputs.cache, u.force_update, || {
                weather::request_with_wait(&adaptive, horizon, u.inputs.transport, u.inputs.wait)
                    .map_err(data_error)
            })
            .map(std::borrow::Cow::Owned)
            .map_err(Error::from)
        },
        || sky(lat, lon).map_err(Error::from),
    )
    .map_err(data_error)?;
    if let Some(time) = stamp {
        u.base.update_datetime = Some(datetime_in(time, zone)?);
    }
    Ok(())
}
