//! prediction/pvforecastakkudoktorlocal.py linked to the EMS measurement and request stores.

use super::{field, planes, site, sky};
use eos_cache::{
    cache_in_file::{Control, Function, Signature},
    digest::Md5,
};
use eos_config::{base::attr, config::ConfigEos};
use eos_coremodel::error::{PyError, class_name};
use eos_data::{
    DataError, Result,
    measurement::Measurement,
    sequence::DataSequence,
    timestamp::{Bound, datetime_utc, instant_us},
};
use eos_prediction::{Update, cache_request};
use eos_pvlocal::{
    Settings,
    calibration::{MeterSource, Period, Window},
    local::{self, LocalInputs},
    local_plane, weather,
};
use eos_pydantic::value::Value;
use eos_time::{duration::Duration, timedelta::Num};
use std::cell::RefCell;

const PATHS: &[&str] = &[
    "general/latitude",
    "general/longitude",
    "prediction/hours",
    "prediction/historic_hours",
    "pvforecast/akkudoktor",
];

/// Whether PVForecastAkkudoktor should dispatch to the Open-Meteo backend.
pub fn is_local(config: &ConfigEos) -> bool {
    attr(field(config, "pvforecast", "akkudoktor"), "backend").and_then(Value::as_str_like)
        == Some("local")
}

struct Production<'a> {
    store: RefCell<&'a mut Measurement>,
    keys: Vec<String>,
}

impl<'a> Production<'a> {
    fn new(store: &'a mut Measurement, config: &ConfigEos) -> Result<Self> {
        let keys = match field(config, "measurement", "pv_production_emr_keys") {
            Value::List(keys) if keys.len() > 256 => {
                return Err(DataError::not_supported("Too many PV meters"));
            }
            Value::List(keys) => keys
                .iter()
                .map(|k| {
                    k.as_str_like()
                        .map(str::to_owned)
                        .ok_or_else(|| DataError::type_error("Expected a PV measurement key"))
                })
                .collect::<Result<_>>()?,
            _ => Vec::new(),
        };
        Ok(Self {
            store: RefCell::new(store),
            keys,
        })
    }
}

impl MeterSource for Production<'_> {
    fn period(&self) -> Result<Period> {
        if self.keys.is_empty() {
            return Ok(None);
        }
        let mut store = self.store.borrow_mut();
        if store
            .sequence
            .db_count_records()?
            .saturating_mul(self.keys.len())
            > 2_000_000
        {
            return Err(DataError::not_supported("PV meter history too large"));
        }
        store
            .keys_common_period(&self.keys, "PVForecastAkkudoktorLocal")?
            .map(|p| Ok((instant_us(&p.first)?, instant_us(&p.last)?)))
            .transpose()
    }

    fn stamps(&self, start: i64, end: i64) -> Result<Vec<Vec<i64>>> {
        self.store
            .borrow_mut()
            .keys_valid_datetimes(&self.keys, &datetime_utc(start)?, &datetime_utc(end)?)?
            .into_values()
            .map(|dates| dates.iter().map(instant_us).collect())
            .collect()
    }

    fn energy(&self, grid: Window) -> Result<Vec<f64>> {
        let interval = Duration::from_seconds(Num::Int(grid.step / 1_000_000))?;
        let rows = self.store.borrow_mut().meter_energy_kwh(
            &self.keys,
            &datetime_utc(grid.start)?,
            &datetime_utc(grid.end)?,
            &interval,
        )?;
        let mut total = Vec::new();
        for (_, slots) in rows {
            if total.is_empty() {
                total = slots;
            } else {
                for (sum, energy) in total.iter_mut().zip(slots) {
                    *sum += energy;
                }
            }
        }
        Ok(total)
    }

    fn conversion(&self, consumer: &'static str, error: Option<String>) {
        let mut store = self.store.borrow_mut();
        if error.is_some() {
            store.report_conversion_failure(consumer);
        } else {
            store.clear_conversion_failure(consumer);
        }
    }
}

// As in eos-weather, repr(self) contributes the records to the base cache key.
fn function(sequence: &mut DataSequence) -> Result<Function> {
    let mut digest = Md5::new();
    sequence.visit_records(Bound::Start, Bound::End, |row| {
        digest.update(
            row.0
                .try_repr()
                .map_err(|e| DataError::from_value_error(&e))?
                .as_bytes(),
        );
        digest.update(b"\n");
        Ok(())
    })?;
    Ok(Function {
        name: "_request_local_forecast".into(),
        qualname: "PVForecastAkkudoktorLocal._request_local_forecast".into(),
        signature: Signature(vec![]),
        code_hash: format!("PVForecastAkkudoktorLocal-v1-{}", digest.hexdigest()),
    })
}

/// The local branch of `PVForecastAkkudoktor._update_data`. The outer provider
/// checks planes before dispatching. The local backend checks enabled again.
pub fn update_local(u: &mut Update<'_, '_>) -> Result<()> {
    let c = u.inputs.config;
    let planes = planes(c)?;
    let provider = field(c, "pvforecast", "provider").as_str_like();
    if !local::enabled(provider) {
        return Ok(());
    }
    let settings = Settings::new(field(c, "pvforecast", "akkudoktor"))?;
    let planes = planes.iter().map(local_plane).collect::<Result<Vec<_>>>()?;
    let mut site = site(u)?;
    if let (Some(lat), Some(lon)) = (site.latitude, site.longitude) {
        // Open-Meteo's elevation takes precedence. The model reports a
        // missing grid cell only if the service omitted elevation too.
        site.altitude_raw = sky(lat, lon).ok().map(|cell| cell.altitude);
    }
    let function = function(&mut u.base.sequence)?;
    let inputs = LocalInputs {
        provider,
        settings: &settings,
        planes: &planes,
        site: &site,
        start: u
            .inputs
            .start
            .map(instant_us)
            .transpose()?
            .unwrap_or_else(eos_time::context::now_us),
        measurements: Production::new(u.inputs.measurement, c)?,
        delay: u.inputs.wait,
    };
    let time = local::update_with_request(&mut u.base.sequence, &inputs, || {
        let cache = cache_request(c, PATHS, function, None)?;
        let control = Control {
            force_update: Some(u.force_update),
            ..Default::default()
        };
        cache
            .call(u.inputs.cache, &[], &[], &control, |_, _| {
                weather::request_local_forecast(&settings, &site, u.inputs.transport, u.inputs.wait)
                    .map_err(|e| PyError::new(class_name(&e.class), e.message))
            })
            .map_err(DataError::from_core)
    })?;
    if time.is_some() {
        u.base.update_datetime = time;
    }
    Ok(())
}
