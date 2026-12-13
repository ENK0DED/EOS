//! `prediction/pvforecastpvlib.py:PVForecastPVLib`. The two CEC tables are
//! reusable inputs. Rebuild them from the trusted distribution CSVs instead of
//! loading Python pickles.

use crate::{NO_PLANES, bounds, index, write};
use eos_data::{
    DataError, Result,
    sequence::DataSequence,
    timestamp::{datetime_in, instant_us},
};
use eos_pvlib::{
    prediction::pvforecastpvlib::{self as pv, ModelError, PvlibPowerError},
    sam::SamDatabase,
};
use eos_time::{
    datetime::{DateTime, Units},
    timedelta::Num,
};

/// Provider ID.
pub const PROVIDER_ID: &str = "PVForecastPVLib";
/// `PVForecastProvider.enabled`.
pub fn enabled(provider: Option<&str>) -> bool {
    provider == Some(PROVIDER_ID)
}

/// CEC databases for the model chain.
pub struct Databases {
    /// Module table.
    pub modules: SamDatabase,
    /// Inverter table.
    pub inverters: SamDatabase,
}

impl Databases {
    /// `_update_cec_database` on trusted, bundled CSV contents. Each triple is
    /// the current SAM library, the library shipped with pvlib and the EMHASS additions.
    pub fn from_csv(modules: [&str; 3], inverters: [&str; 3]) -> Result<Self> {
        let table = |[sam, old, custom]: [&str; 3]| {
            pv::update_cec_database(sam, old, custom).map_err(|e| DataError::value(e.to_string()))
        };
        Ok(Self {
            modules: table(modules)?,
            inverters: table(inverters)?,
        })
    }
}

/// Arguments to the prediction store's `keys_to_dataframe`.
pub struct Query {
    /// Weather keys in request order.
    pub keys: [&'static str; 8],
    /// Local midnight of the run day as UTC microseconds.
    pub start: i64,
    /// Run start plus prediction hours as UTC microseconds.
    pub end: i64,
    /// Interval in seconds.
    pub interval: i64,
    /// Gap filling method.
    pub fill: &'static str,
    /// Slot aggregation method.
    pub resample: &'static str,
    /// Skip missing samples.
    pub dropna: bool,
    /// Boundary treatment.
    pub boundary: &'static str,
    /// Align to slot grid.
    pub align: bool,
}

/// Inputs to the CEC forecast. No network request is made by this provider.
pub struct PvlibInputs<'a> {
    /// Energy management start in its original zone.
    pub start: &'a DateTime,
    /// Prediction horizon.
    pub hours: i64,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
    /// Byte at the location in pvlib's altitude grid.
    pub altitude_raw: u8,
    /// PV configurations.
    pub planes: &'a [pv::Plane],
    /// Tables from [Databases::from_csv].
    pub databases: &'a Databases,
    /// Already resampled prediction columns, including their index.
    pub weather: &'a dyn Fn(Query) -> Result<pv::PvWeather<'a>>,
}

/// `add_cyclic_hour_features`: sine and cosine of fractional wall-clock hour.
pub fn cyclic_hours(times: &[i64], zone: &str) -> Result<(Vec<f64>, Vec<f64>)> {
    index(times)?;
    let mut sin = Vec::with_capacity(times.len());
    let mut cos = Vec::with_capacity(times.len());
    for &t in times {
        let dt = datetime_in(t, zone)?.n;
        let hour = f64::from(dt.hour) + f64::from(dt.minute) / 60.0;
        let angle = std::f64::consts::TAU * hour / 24.0;
        sin.push(angle.sin());
        cos.push(angle.cos());
    }
    Ok((sin, cos))
}

/// Solar elevation and azimuth at sea level, as in `compute_solar_angles`.
pub fn solar_angles(times: &[i64], latitude: f64, longitude: f64) -> Result<pv::SolarAngles> {
    Ok(pv::compute_solar_angles(
        &index(times)?,
        latitude,
        longitude,
    ))
}

/// Weather to prepare for a run when the store is read before calling [update].
pub fn weather_query(start: &DateTime, hours: i64) -> Result<Query> {
    Ok(Query {
        keys: [
            "weather_temp_air",
            "weather_relative_humidity",
            "weather_preciptable_water",
            "weather_total_clouds",
            "weather_wind_speed",
            "weather_ghi",
            "weather_dhi",
            "weather_dni",
        ],
        start: instant_us(&start.start_of("day")?)?,
        end: instant_us(&start.add(&Units {
            hours: Num::Int(hours),
            ..Default::default()
        })?)?,
        interval: 900,
        fill: "linear",
        resample: "mean",
        dropna: true,
        boundary: "context",
        align: true,
    })
}

// WAITING (eos-data provider): connect the prediction store to the weather query.
/// `_update_data`: run the CEC model and store the unrounded DC and AC powers.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &PvlibInputs<'_>,
    _transport: &dyn eos_requests::Transport,
) -> Result<()> {
    if inputs.planes.is_empty() {
        return Err(DataError::value(NO_PLANES));
    }
    let query = weather_query(inputs.start, inputs.hours)?;
    let w = (inputs.weather)(query)?;
    bounds(w.index.len(), inputs.planes.len())?;
    if [w.temp_air, w.wind_speed, w.ghi, w.dhi, w.dni]
        .iter()
        .any(|c| c.len() != w.index.len())
    {
        return Err(DataError::value("PV weather column length mismatch"));
    }
    let power = pv::calculate_pvlib_power(
        &w,
        inputs.latitude,
        inputs.longitude,
        inputs.altitude_raw,
        inputs.planes,
        &inputs.databases.modules,
        &inputs.databases.inverters,
    )
    .map_err(|e| match e {
        PvlibPowerError::Model(ModelError::UnknownModel(key)) => DataError::key(key.0),
        _ => DataError::new(e.kind().unwrap_or("ValueError"), e.to_string()),
    })?;
    for ((&time, dc), ac) in w
        .index
        .nanoseconds()
        .iter()
        .zip(power.pv_dc_power)
        .zip(power.ac_power)
    {
        write(sequence, time / 1000, dc, ac)?;
    }
    Ok(())
}
