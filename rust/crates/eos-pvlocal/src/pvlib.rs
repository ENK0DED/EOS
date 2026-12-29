//! `prediction/pvforecastpvlib.py:PVForecastPVLib`. The two CEC tables are
//! reusable inputs. Rebuild them from the trusted distribution CSVs instead of
//! loading Python pickles.

use crate::{AC, DC, HOUR, NO_PLANES, bounds, index, write};
use eos_data::{
    DataError, Result,
    sequence::DataSequence,
    timestamp::{datetime_in, instant_us},
};
use eos_pvlib::{
    prediction::pvforecastpvlib::{self as pv, ModelError, PvlibPowerError},
    sam::SamDatabase,
    times::{DatetimeIndex, Unit},
};
use eos_time::{
    datetime::{DateTime, Units},
    timedelta::Num,
};
use std::collections::BTreeSet;

const MODULE: &str = "prediction.pvforecastpvlib";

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

/// What the provider warned about already, kept from one update to the next.
#[derive(Default)]
pub struct Reported {
    /// End of the weather data within the horizon, UTC microseconds.
    weather_end: Option<i64>,
    /// Ignored and defaulted settings.
    features: BTreeSet<String>,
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
    /// Already resampled prediction columns, including their index. Wind speed in km/h.
    pub weather: &'a dyn Fn(Query) -> Result<pv::PvWeather<'a>>,
    /// Instants of the stored values of each of [REQUIRED] since [stamps_start].
    pub stamps: &'a [Vec<i64>; 4],
    /// `weather.provider`.
    pub weather_provider: Option<&'a str>,
    /// `general.timezone`.
    pub zone: &'a str,
}

/// Weather the calculation cannot do without (`_weather_end`).
pub const REQUIRED: [&str; 4] = [
    "weather_temp_air",
    "weather_ghi",
    "weather_dni",
    "weather_dhi",
];

/// First instant whose stored values count for the end of the weather data.
pub fn stamps_start(start: &DateTime) -> Result<DateTime> {
    Ok(start.start_of("day")?.subtract(&Units {
        days: Num::Int(1),
        ..Default::default()
    })?)
}

/// `_weather_end`: the end of the value that ends first, or `day` without values.
///
/// Python compares the ends by their local time and takes the first of equal ones. In the
/// repeated hour of autumn that is not always the earliest moment.
fn weather_end(inputs: &PvlibInputs<'_>, day: DateTime) -> Result<DateTime> {
    let mut first: Option<DateTime> = None;
    for stamps in inputs.stamps {
        let Some(&last) = stamps.last() else {
            return Ok(day);
        };
        // The usual distance of the values: there may be a gap before the last one.
        let mut steps: Vec<_> = stamps.windows(2).map(|p| p[1] - p[0]).collect();
        let step = if steps.is_empty() {
            HOUR
        } else {
            let middle = (steps.len() - 1) / 2;
            *steps.select_nth_unstable(middle).1
        };
        let end = datetime_in(last + step, inputs.zone)?;
        if first.as_ref().is_none_or(|first| end.n < first.n) {
            first = Some(end);
        }
    }
    Ok(first.unwrap_or(day))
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

/// `_update_data`: run the CEC model and store the unrounded DC and AC powers.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &PvlibInputs<'_>,
    reported: &mut Reported,
    _transport: &dyn eos_requests::Transport,
) -> Result<()> {
    if inputs.planes.is_empty() {
        eos_log::error!(MODULE, "Configuration error: {NO_PLANES}");
        return Err(DataError::value(NO_PLANES));
    }
    let query = weather_query(inputs.start, inputs.hours)?;
    let end = query.end;
    let w = (inputs.weather)(query)?;
    bounds(w.index.len(), inputs.planes.len())?;
    if [w.temp_air, w.wind_speed, w.ghi, w.dhi, w.dni]
        .iter()
        .any(|c| c.len() != w.index.len())
    {
        return Err(DataError::value("PV weather column length mismatch"));
    }
    let mut rows = w.index.len();
    if rows > 0 {
        // The weather is extrapolated to the end of the horizon with its last values. That
        // is no forecast: leave the time behind the weather data without PV power.
        let weather_end = weather_end(inputs, inputs.start.start_of("day")?)?;
        for key in [DC, AC] {
            sequence.key_delete_by_datetime(key, Some(&weather_end), None)?;
        }
        let known = instant_us(&weather_end)?;
        if known >= end {
            reported.weather_end = None;
        } else {
            let end = inputs.start.add(&Units {
                hours: Num::Int(inputs.hours),
                ..Default::default()
            })?;
            let message = format!(
                "PVForecastPVLib: the weather data of '{}' end at {}, before the end of the prediction at {}. There is no PV forecast from then on.",
                inputs.weather_provider.unwrap_or("None"),
                weather_end.str()?,
                end.str()?
            );
            if reported.weather_end.replace(known) == Some(known) {
                eos_log::debug!(MODULE, "{message}");
            } else {
                eos_log::warning!(MODULE, "{message}");
            }
            rows = w
                .index
                .nanoseconds()
                .partition_point(|&ns| ns < known * 1000);
            if rows == 0 {
                return Err(DataError::value(message));
            }
        }
    }
    let index = DatetimeIndex::new(w.index.nanoseconds()[..rows].to_vec(), Unit::Microsecond)
        .map_err(|e| DataError::value(e.to_string()))?;
    // Stored in km/h, the temperature model expects m/s.
    let wind_speed: Vec<_> = w.wind_speed[..rows].iter().map(|v| v / 3.6).collect();
    let w = pv::PvWeather {
        index: &index,
        temp_air: &w.temp_air[..rows],
        wind_speed: &wind_speed,
        ghi: &w.ghi[..rows],
        dhi: &w.dhi[..rows],
        dni: &w.dni[..rows],
    };
    let power = pv::calculate_pvlib_power(
        &w,
        inputs.latitude,
        inputs.longitude,
        inputs.altitude_raw,
        inputs.planes,
        &inputs.databases.modules,
        &inputs.databases.inverters,
        &mut reported.features,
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
