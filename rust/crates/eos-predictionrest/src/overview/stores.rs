//! `server/eos.py:fastapi_prediction_overview_get`: the settings and the stored series of
//! this process for the overview.

use std::io::Read as _;
use std::path::PathBuf;

use eos_commonsettings::runtime;
use eos_config::{base::attr, config::ConfigEos};
use eos_data::{Result as DataResult, measurement::Measurement, series::Series};
use eos_http::{
    app::HandlerResult,
    eosroutes::RouteRow,
    params::{Arguments, Default as DefaultArg, Signature},
    problem::Raised,
    request::Request,
};
use eos_prediction::Prediction;
use eos_pydantic::{
    schema::{Meta, Type},
    value::Value,
};
use eos_time::{context::now_us, datetime::DateTime};

use super::{Battery, Settings, Source, Zone, build};
use crate::{Runtime, State, data_problem, internal, parameter, query, response};

const TITLE: &str = "Prediction overview failed";
/// Meter readings behind one answer: 22 days of a few meters that report every second.
const MAX_READINGS: usize = 10_000_000;
/// Bytes of the quantile file; the model writes a few kilobytes.
const MAX_BAND_BYTES: u64 = 4 * 1024 * 1024;

/// The entries of a dict of devices or zones; no entry without the setting.
fn entries(value: Option<&Value>) -> impl Iterator<Item = (String, &Value)> {
    let dict = match value {
        Some(Value::Dict(dict)) => Some(dict),
        _ => None,
    };
    dict.into_iter()
        .flat_map(|dict| dict.iter().map(|(id, value)| (id.str(), value)))
}

fn text(value: &Value, name: &str) -> Option<String> {
    attr(value, name)
        .and_then(Value::as_str_like)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn texts(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => items.iter().map(Value::str).collect(),
        _ => Vec::new(),
    }
}

impl Settings {
    /// The settings of the running configuration.
    fn read(config: &ConfigEos, timezone: String) -> Self {
        let section = |name| config.section(name);
        let within = |name, field| section(name).and_then(|section| attr(section, field));
        let percentage = |device: &Value, name| attr(device, name).and_then(super::number);
        let planes = match within("pvforecast", "planes") {
            Some(Value::List(planes)) => &planes[..],
            _ => &[],
        };
        Self {
            timezone,
            providers: ["pvforecast", "load", "elecprice", "weather", "presence"]
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), text(section(name)?, "provider")?)))
                .collect(),
            pv_meters: texts(within("measurement", "pv_production_emr_keys")),
            load_meters: texts(within("measurement", "load_emr_keys")),
            plane_names: planes
                .iter()
                .filter_map(|plane| Some((text(plane, "measurement_key")?, text(plane, "name")?)))
                .collect(),
            batteries: entries(within("devices", "batteries"))
                .map(|(id, battery)| {
                    let device = text(battery, "device_id").unwrap_or_else(|| id.clone());
                    Battery {
                        id,
                        soc_key: format!("{device}-soc-factor"),
                        min_soc: percentage(battery, "min_soc_percentage"),
                        max_soc: percentage(battery, "max_soc_percentage"),
                    }
                })
                .collect(),
            heat_sources: entries(within("devices", "heat_sources"))
                .map(|(id, source)| (id, text(source, "electric_power_measurement_key")))
                .collect(),
            zones: entries(within("thermal", "zones"))
                .map(|(id, zone)| Zone {
                    id,
                    presence_area: text(zone, "presence_area_id"),
                    room_key: text(zone, "room_temperature_measurement_key"),
                    outdoor_key: text(zone, "outdoor_temperature_measurement_key"),
                })
                .collect(),
        }
    }
}

/// The containers of this process.
struct Stores<'a> {
    config: &'a ConfigEos,
    measurement: &'a mut Measurement,
    prediction: &'a mut Prediction,
    runtime: &'a mut dyn Runtime,
    now: DateTime,
}

impl Source for Stores<'_> {
    fn prediction(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Series>> {
        // The keys of the enabled providers.
        if !self
            .prediction
            .record_keys(self.config)
            .iter()
            .any(|known| known == key)
        {
            return Ok(None);
        }
        known(
            self.prediction
                .key_to_raw_series(self.config, key, Some(start), Some(end), true),
        )
    }

    fn measurement(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Series>> {
        known(
            self.measurement
                .sequence
                .key_to_raw_series(key, Some(start), Some(end), true),
        )
    }

    fn meters(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Vec<Vec<f64>>> {
        let hour = query::interval("1 hour")?;
        let energy =
            self.measurement
                .meter_energy_kwh_limited(keys, start, end, &hour, MAX_READINGS)?;
        Ok(energy.into_iter().map(|(_, values)| values).collect())
    }

    fn price_band(&mut self) -> std::io::Result<Option<String>> {
        let folder = self
            .config
            .get_nested_value("general/data_folder_path")
            .map_err(|_| std::io::Error::other("no data folder"))?;
        let path: PathBuf = self
            .config
            .cwd()
            .join(folder.str())
            .join("elecprice_residualload/uncertainty.json");
        let mut text = String::new();
        let file =
            match eos_settings::fs::open_regular(std::fs::OpenOptions::new().read(true), &path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
        if file.take(MAX_BAND_BYTES + 1).read_to_string(&mut text)? as u64 > MAX_BAND_BYTES {
            return Err(std::io::Error::other("the file is too large"));
        }
        Ok(Some(text))
    }

    fn learning(&mut self) -> Option<Value> {
        self.runtime.pv_learning(self.config)
    }

    fn absences(&mut self) -> Option<Value> {
        self.runtime.absences(self.config, &self.now)
    }

    fn warn(&mut self, message: &str) {
        let log = self.config.scoped(|| runtime::current().log.clone());
        log.log("WARNING", message);
    }
}

/// `except KeyError: return None`.
fn known(series: DataResult<Series>) -> DataResult<Option<Series>> {
    match series {
        Err(error) if error.is_key_error() => Ok(None),
        series => series.map(Some),
    }
}

fn days(args: &Arguments, name: &str) -> Result<usize, Raised> {
    match args.get(name) {
        Some(Value::Int(days)) => days
            .as_i64()
            .and_then(|days| usize::try_from(days).ok())
            .ok_or_else(|| internal(())),
        _ => Err(internal(())),
    }
}

/// `GET /v1/prediction/overview`.
pub(crate) fn read(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let bounded = |name: &str, most: i64, default: i64| {
        let bounds = vec![Meta::Ge(1_i64.into()), Meta::Le(most.into())];
        parameter(
            name,
            Type::annotated(Type::Int, bounds),
            DefaultArg::Value(Value::from(default)),
        )
    };
    let args = Signature::new(row.1)
        .param(bounded("past_days", 14, 7)?)
        .param(bounded("future_days", 7, 3)?)
        .solve(request)?;
    let settings = Settings::read(state.config, crate::location_timezone(state.config)?);
    let now = eos_data::timestamp::datetime_utc(now_us()).map_err(internal)?;
    let plan = state.runtime.plan(state.config);
    let mut stores = Stores {
        config: state.config,
        measurement: state.measurement,
        prediction: state.prediction,
        runtime: state.runtime,
        now: now.clone(),
    };
    let overview = build(
        &settings,
        &now,
        days(&args, "past_days")?,
        days(&args, "future_days")?,
        &mut stores,
        plan.as_ref(),
    )
    .map_err(|error| data_problem(TITLE, error))?;
    response(row, Type::Any, overview)
}
