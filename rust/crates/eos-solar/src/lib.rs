//! Offline solar inputs, weather providers and both local PV model chains.
//! See `prepare.py` for packaging. No provider reads the tables until it needs them.

mod data;
mod local;
pub use data::{databases, inverters, modules, sky};
pub use local::{is_local, update_local};

use eos_config::{base::attr, config::ConfigEos};
use eos_data::{
    DataError, Result,
    sequence::SeriesQuery,
    timestamp::{datetime_utc, instant_us, now},
};
use eos_prediction::{Prediction, Update};
use eos_pvlib::{
    prediction::pvforecastpvlib::PvWeather,
    times::{DatetimeIndex, Unit},
};
use eos_pvlocal::{pvlib, pvlib_plane, weather::Site};
use eos_pydantic::value::Value;
use eos_time::{duration::Duration, timedelta::Num};
use eos_weather::{
    weatherabc::WeatherInputs, weatherbrightsky, weatherclearoutside, weatheropenmeteo,
};
use std::cell::Cell;

/// Install the three weather services and PVForecastPVLib. The shared
/// PVForecastAkkudoktor ID is installed separately by [register_akkudoktor].
pub fn register(prediction: &mut Prediction) -> Result<()> {
    for id in [
        weatherbrightsky::PROVIDER_ID,
        weatherclearoutside::PROVIDER_ID,
        weatheropenmeteo::PROVIDER_ID,
    ] {
        prediction.set_updater(id, weather)?;
    }
    prediction.set_updater(pvlib::PROVIDER_ID, update_pvlib)
}

/// Route the shared provider ID according to the current backend on every update.
pub fn register_akkudoktor(
    prediction: &mut Prediction,
    mut remote: impl FnMut(&mut Update<'_, '_>) -> Result<()> + 'static,
) -> Result<()> {
    prediction.set_updater(eos_pvlocal::local::PROVIDER_ID, move |u| {
        if is_local(u.inputs.config) {
            update_local(u)
        } else {
            remote(u)
        }
    })
}

fn field<'a>(config: &'a ConfigEos, section: &str, name: &str) -> &'a Value {
    config
        .section(section)
        .and_then(|v| attr(v, name))
        .unwrap_or(&Value::None)
}

fn planes(config: &ConfigEos) -> Result<&[Value]> {
    match field(config, "pvforecast", "planes") {
        Value::List(items) if items.len() > 256 => {
            Err(DataError::not_supported("Too many PV planes"))
        }
        Value::List(items) if !items.is_empty() => Ok(items),
        _ => Err(DataError::value(
            "Requested PV forecast, but no planes configured.",
        )),
    }
}

fn site(u: &Update<'_, '_>) -> Result<Site> {
    let c = u.inputs.config;
    let coordinate = |name| match field(c, "general", name) {
        Value::Float(value) => Some(*value),
        Value::Int(value) => Some(value.to_f64_saturating()),
        _ => None,
    };
    let timezone = c
        .get_nested_value("general/timezone")
        .map_err(DataError::from_model)?;
    Ok(Site {
        latitude: coordinate("latitude"),
        longitude: coordinate("longitude"),
        timezone: timezone.as_str_like().map(str::to_owned),
        hours: u.window.hours,
        historic_hours: match field(c, "prediction", "historic_hours") {
            Value::Int(n) => n.as_i64(),
            _ => None,
        },
        altitude_raw: None,
    })
}

fn weather(u: &mut Update<'_, '_>) -> Result<()> {
    let site = site(u)?;
    let update = match u.id {
        weatherbrightsky::PROVIDER_ID => weatherbrightsky::update,
        weatherclearoutside::PROVIDER_ID => weatherclearoutside::update,
        weatheropenmeteo::PROVIDER_ID => weatheropenmeteo::update,
        _ => return Err(DataError::value("Unknown weather service")),
    };
    let cell = match (u.id, site.latitude, site.longitude) {
        (weatheropenmeteo::PROVIDER_ID, _, _) => None,
        (_, Some(lat), Some(lon)) => Some(sky(lat, lon)?),
        _ => None,
    };
    let time = Cell::new(None);
    let inputs = WeatherInputs {
        latitude: site.latitude,
        longitude: site.longitude,
        timezone: site.timezone.as_deref(),
        // A standalone refresh can precede the first EMS run. The two
        // JSON services use to_datetime(None) for both missing bounds.
        start: u.inputs.start.cloned().map_or_else(now, Ok)?,
        hours: u.inputs.start.and(site.hours),
        sky: cell,
        registry: u.inputs.cache,
        force_update: u.force_update,
        update_datetime: &time,
    };
    let result = update(&mut u.base.sequence, &inputs, u.inputs.transport);
    // The request sets the timestamp before parsing rows, even on a later
    // partial failure. A cache hit leaves the previous timestamp intact.
    if let Some(time) = time.into_inner() {
        u.base.update_datetime = Some(time);
    }
    result
}

// prediction/pvforecastpvlib.py:PVForecastPVLib._update_data. The weather
// provider already ran in registry order. Use the same keys, boundaries and
// quarter-hour grid as the Python call, including the three unused columns.
fn update_pvlib(u: &mut Update<'_, '_>) -> Result<()> {
    let c = u.inputs.config;
    let planes = planes(c)?
        .iter()
        .map(pvlib_plane)
        .collect::<Result<Vec<_>>>()?;
    let start = u.inputs.start.ok_or_else(|| {
        DataError::new(
            "AttributeError",
            "'NoneType' object has no attribute 'start_of'",
        )
    })?;
    let hours = u
        .window
        .hours
        .ok_or_else(|| DataError::type_error("bad operand type for abs(): 'NoneType'"))?;
    let q = pvlib::weather_query(start, hours)?;
    let slots = q.end.abs_diff(q.start).div_ceil(900_000_000);
    if slots > 16_384 || slots * planes.len() as u64 > 1_048_576 {
        return Err(DataError::not_supported(
            "PV forecast exceeds the row or plane limit",
        ));
    }
    let frame = u.others.keys_to_dataframe(
        c,
        &q.keys.map(String::from),
        &SeriesQuery {
            start: Some(datetime_utc(q.start)?),
            end: Some(datetime_utc(q.end)?),
            interval: Some(Duration::from_seconds(Num::Int(q.interval))?),
            fill_method: Some(q.fill.into()),
            resample_method: q.resample.into(),
            dropna: q.dropna,
            boundary: q.boundary.into(),
            align_to_interval: q.align,
        },
    )?;
    let times = frame
        .index
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|dt| {
            instant_us(dt)?
                .checked_mul(1000)
                .ok_or_else(|| DataError::value("Timestamp outside pvlib range"))
        })
        .collect::<Result<Vec<_>>>()?;
    let index = DatetimeIndex::new(times, Unit::Microsecond)
        .map_err(|e| DataError::value(e.to_string()))?;
    let column = |key| {
        frame
            .columns
            .iter()
            .find(|col| col.name == key)
            .map(|col| col.values.as_floats())
            .ok_or_else(|| DataError::key(key))
    };
    let temp_air = column("weather_temp_air")?;
    let wind_speed = column("weather_wind_speed")?;
    let ghi = column("weather_ghi")?;
    let dhi = column("weather_dhi")?;
    let dni = column("weather_dni")?;
    let site = site(u)?;
    let (latitude, longitude) = site.latitude.zip(site.longitude).ok_or_else(|| {
        DataError::type_error("unsupported operand type(s) for -: 'NoneType' and 'float'")
    })?;
    let inputs = pvlib::PvlibInputs {
        start,
        hours,
        latitude,
        longitude,
        altitude_raw: sky(latitude, longitude)?.altitude,
        planes: &planes,
        databases: databases()?,
        weather: &|_| {
            Ok(PvWeather {
                index: &index,
                temp_air: &temp_air,
                wind_speed: &wind_speed,
                ghi: &ghi,
                dhi: &dhi,
                dni: &dni,
            })
        },
    };
    // This provider does not set update_datetime.
    pvlib::update(&mut u.base.sequence, &inputs, u.inputs.transport)
}
