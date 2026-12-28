//! Offline worker adapters for the REST recordings. All provider calculations
//! use dispatched, real data-layer updates and the case's HTTP fixtures.

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_config::config::ConfigEos;
use eos_data::{Result, measurement::Measurement, timestamp::datetime_in};
use eos_loadfeed::loadakkudoktor::{self as load, LoadInputs, Meter};
use eos_prediction::{Inputs, Prediction, Update};
use eos_predictionrest::Runtime;
use eos_pricefeed::{
    elecpriceabc::{PriceInputs, State},
    elecpriceakkudoktor,
};
use eos_pvfeed::{
    PlaneInputs,
    akkudoktor::{self, AkkudoktorInputs},
};
use eos_pvlocal::pvlib::Databases;
use eos_pydantic::value::{ModelInstance, Value};
use eos_requests::Fixtures;
use eos_time::{context::now_us, datetime::DateTime};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

fn model<'a>(config: &'a ConfigEos, section: &str) -> &'a ModelInstance {
    let Value::Model(value) = config.section(section).unwrap() else {
        panic!("expected section {section}")
    };
    value
}

fn zone(config: &ConfigEos) -> String {
    config.get_nested_value("general/timezone").unwrap().str()
}

fn prices(u: &mut Update<'_, '_>) -> Result<()> {
    let mut state = State {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
        ..State::default()
    };
    let mut inputs = PriceInputs {
        cache: Some(u.inputs.cache),
        settings: model(u.inputs.config, "elecprice"),
        timezone: &zone(u.inputs.config),
        start: u.inputs.start,
        hours: u.window.hours,
        force_update: u.force_update,
        fees: u.others.selected_sequence(u.inputs.config, "elecfee"),
        state: &mut state,
        wait: &|_| {},
    };
    let outcome =
        elecpriceakkudoktor::update(&mut u.base.sequence, &mut inputs, u.inputs.transport);
    *u.highest_orig_datetime = state.highest_orig_datetime;
    u.base.update_datetime = state.update_datetime;
    outcome
}

fn pv(u: &mut Update<'_, '_>) -> Result<()> {
    let config = u.inputs.config;
    let coordinate = |path| match config.get_nested_value(path).unwrap() {
        Value::Float(x) => Some(x),
        _ => None,
    };
    let inputs = AkkudoktorInputs {
        site: PlaneInputs {
            settings: model(config, "pvforecast"),
            latitude: coordinate("general/latitude"),
            longitude: coordinate("general/longitude"),
            zone: Some(&zone(config)),
        },
        start: u.inputs.start.unwrap(),
        hours: u.window.hours.unwrap(),
        latitude_offset: &|| 0.0005,
    };
    u.base.update_datetime = Some(akkudoktor::update(
        &mut u.base.sequence,
        &inputs,
        u.inputs.transport,
    )?);
    Ok(())
}

fn loads(u: &mut Update<'_, '_>) -> Result<()> {
    let start = u.inputs.start.unwrap();
    let keys = match u
        .inputs
        .config
        .get_nested_value("measurement/load_emr_keys")
        .unwrap()
    {
        Value::List(keys) => keys.iter().map(Value::str).collect(),
        _ => Vec::new(),
    };
    let measurement = &mut u.inputs.measurement;
    let period = measurement.keys_common_period(&keys, u.id)?;
    let readings = if let Some(p) = &period
        && let Some((from, end)) = load::measurement_window(start, &p.first, &p.last)?
    {
        measurement.load_total_kwh(Some(&from), Some(&end), None)?
    } else {
        Vec::new()
    };
    let inputs = LoadInputs {
        settings: model(u.inputs.config, "load"),
        start,
        hours: u.window.hours.unwrap(),
        zone: Some(&zone(u.inputs.config)),
        keys: &keys,
        meter: period.as_ref().map(|p| Meter {
            first: &p.first,
            last: &p.last,
            readings: Ok(&readings),
        }),
    };
    let update = if u.id == "LoadAkkudoktorAdjusted" {
        load::update_adjusted
    } else {
        load::update
    };
    u.base.update_datetime = Some(update(&mut u.base.sequence, &inputs, u.inputs.transport)?.0);
    Ok(())
}

/// Provider, `force_enable` and `force_update` of an update.
pub type Call = (String, bool, bool);

pub struct Worker {
    cache: Registry,
    transport: Fixtures,
    /// The provider of each update (empty: all) with its flags.
    pub updates: Vec<Call>,
    pub fail_run: bool,
}

impl Worker {
    pub fn new(root: &Path, fixtures: &serde_json::Value, p: &mut Prediction) -> Self {
        let cache = Registry::new();
        set_tempdir(&cache, Some(root.to_path_buf()));
        let transport = Fixtures::from_json(&fixtures.to_string()).unwrap();
        p.set_updater("ElecPriceAkkudoktor", prices).unwrap();
        eos_solar::register_akkudoktor(p, pv).unwrap();
        p.set_updater("LoadAkkudoktor", loads).unwrap();
        p.set_updater("LoadAkkudoktorAdjusted", loads).unwrap();
        Self {
            cache,
            transport,
            updates: Vec::new(),
            fail_run: false,
        }
    }
}

/// The cause goes to the log, not to the client.
fn failed(cause: &eos_data::DataError, text: &str) -> eos_data::DataError {
    eprintln!("provider failure: {cause}");
    eos_data::DataError::new("PredictionUpdateError", text)
}

impl Runtime for Worker {
    fn start(&mut self, config: &ConfigEos) -> Result<DateTime> {
        Ok(datetime_in(now_us(), &zone(config))?.start_of("hour")?)
    }
    fn update(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        prediction: &mut Prediction,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.updates
            .push((String::new(), force_enable, force_update));
        if self.fail_run {
            return Err(eos_data::DataError::runtime("EMS unavailable"));
        }
        let slot = self.start(config)?;
        let mut inputs = Inputs::new(
            config,
            measurement,
            Some(&slot),
            &self.cache,
            &self.transport,
        );
        inputs.wait = &|_| {};
        prediction
            .update_data(&mut inputs, force_enable, force_update)
            .map_err(|e| {
                failed(
                    &e,
                    "At least one enabled prediction provider failed, see the EOS log. \
                     The other providers were updated.",
                )
            })
    }
    fn update_provider(
        &mut self,
        config: &ConfigEos,
        measurement: &mut Measurement,
        prediction: &mut Prediction,
        id: &str,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.updates.push((id.into(), force_enable, force_update));
        if self.fail_run {
            return Err(eos_data::DataError::runtime("EMS unavailable"));
        }
        let slot = self.start(config)?;
        let mut inputs = Inputs::new(
            config,
            measurement,
            Some(&slot),
            &self.cache,
            &self.transport,
        );
        inputs.wait = &|_| {};
        prediction
            .update_provider(id, &mut inputs, force_enable, force_update)
            .map_err(|e| {
                failed(
                    &e,
                    &format!("Prediction provider '{id}' failed, see the EOS log."),
                )
            })
    }
}

// Use the same distribution tables as eos-pvlocal's golden tests.
pub fn databases() -> &'static Databases {
    static TABLES: OnceLock<Databases> = OnceLock::new();
    TABLES.get_or_init(|| {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos/data");
        let old = std::env::var_os("EOS_PVLIB_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap())
                    .join(".cache/eos-venv-d7ec2cbe/lib/python3.13/site-packages/pvlib/data")
            });
        let csv = |kind: &str| {
            [
                data.join(format!("cec_{kind}.csv")),
                old.join(format!("sam-library-cec-{kind}-2019-03-05.csv")),
                data.join(format!("emhass_{kind}.csv")),
            ]
            .map(|p| std::fs::read_to_string(p).unwrap())
        };
        Databases::from_csv(
            csv("modules").each_ref().map(String::as_str),
            csv("inverters").each_ref().map(String::as_str),
        )
        .unwrap()
    })
}
