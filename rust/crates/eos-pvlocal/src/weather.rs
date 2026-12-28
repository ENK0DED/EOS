//! Open-Meteo request and UTC weather columns of `pvforecastakkudoktorlocal.py`.

use crate::{MODULE, Settings, bounds, settings::number};
use eos_data::{DataError, Result, foreign, timestamp::instant_us};
use eos_numeric::{np, py};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, ParamValue, Params, Response, Seconds, Timeout, Transport};
use eos_time::parsing;

const URL: &str = "https://api.open-meteo.com/v1/forecast";
/// Weather variables in the request and averaged frame, in order.
pub const VARIABLES: [&str; 6] = [
    "temperature_2m",
    "relative_humidity_2m",
    "wind_speed_10m",
    "shortwave_radiation",
    "diffuse_radiation",
    "direct_normal_irradiance",
];

/// Prediction horizon and location for the local backend.
#[derive(Clone, Debug, Default)]
pub struct Site {
    /// Degrees north.
    pub latitude: Option<f64>,
    /// Degrees east.
    pub longitude: Option<f64>,
    /// Location time zone.
    pub timezone: Option<String>,
    /// Byte of the pvlib altitude grid when Open-Meteo omits elevation.
    pub altitude_raw: Option<u8>,
    /// Prediction hours.
    pub hours: Option<i64>,
    /// History hours.
    pub historic_hours: Option<i64>,
}

// Reused answer (`REQUEST_CACHE_TTL`) and longest interpolated daytime gap
// (`MAX_IRRADIANCE_GAP`), both one hour.
const HOUR_MINUTES: i64 = 60;

/// Forecast days for `hours` of prediction. Open-Meteo answers whole UTC days ending one
/// interval before midnight and an answer is reused for an hour: reserve both, plus the
/// elapsed day.
pub fn forecast_days(hours: Option<i64>, minutes: i64) -> i64 {
    let hours = hours.filter(|h| *h != 0).unwrap_or(48);
    let needed = hours
        .saturating_mul(60)
        .saturating_add(HOUR_MINUTES + minutes);
    (needed / 1440 + i64::from(needed % 1440 > 0) + 1).min(16)
}

/// `_horizon_days`: extend the requested history to rebuild calibration and snow.
pub fn horizon_days(s: &Settings, site: &Site) -> (i64, i64) {
    let days = |hours: i64| hours / 24 + i64::from(hours % 24 > 0);
    let forecast = s
        .forecast
        .unwrap_or_else(|| forecast_days(site.hours, s.minutes));
    let mut past = s
        .past
        .unwrap_or_else(|| days(site.historic_hours.unwrap_or(0)));
    if s.calibrate {
        past = past.max(s.history());
    }
    if s.snow {
        past = past.max(s.lookback);
    }
    (forecast, past.min(92))
}

impl Site {
    pub(crate) fn coordinates(&self) -> Result<(f64, f64)> {
        self.latitude.zip(self.longitude).ok_or_else(|| {
            DataError::value(
                "PVForecastAkkudoktorLocal needs general.latitude and general.longitude",
            )
        })
    }
}

/// `_request_local_forecast` with an injected retry delay (seconds).
pub fn request_local_forecast(
    s: &Settings,
    site: &Site,
    transport: &dyn Transport,
    delay: &dyn Fn(u64),
) -> Result<Value> {
    let (lat, lon) = site.coordinates()?;
    let (forecast, past) = horizon_days(s, site);
    let block = s.block();
    let mut variables = VARIABLES.join(",");
    if s.snow && block == "hourly" {
        variables.push_str(",snowfall,snow_depth");
    }
    let mut params: Vec<(&str, ParamValue)> = vec![
        ("latitude", lat.into()),
        ("longitude", lon.into()),
        (block, variables.into()),
        ("timezone", "UTC".into()),
        ("wind_speed_unit", "ms".into()),
        ("forecast_days", forecast.into()),
        ("past_days", past.into()),
        ("models", s.models.clone().into()),
    ];
    if s.snow && block != "hourly" {
        params.push(("hourly", "snowfall,snow_depth".into()));
    }
    let args = Arguments {
        params: Some(Params::pairs(params)),
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(30))),
        ..Default::default()
    };
    let response = fetch(transport, &args, delay)?;
    // Bound the decoded object graph before the general JSON decoder runs.
    let bytes = &response.content;
    if bytes.len() > 16 * 1024 * 1024
        || bytes
            .iter()
            .filter(|b| matches!(b, b',' | b'[' | b'{' | b':'))
            .count()
            > 1_500_000
    {
        return Err(DataError::not_supported("Open-Meteo response too large"));
    }
    let data = response
        .json()
        .map_err(|e| DataError::new(e.class().name(), e.told()))?;
    match &data {
        Value::Dict(d) if d.get_str(block).is_some() => Ok(data),
        Value::Dict(d) => {
            check_fields(d)?;
            Err(DataError::value(format!(
                "Open-Meteo response is missing the '{block}' block: {}",
                foreign::kind(&data)
            )))
        }
        Value::List(_) | Value::Str(_) => Err(DataError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'keys'", data.type_name()),
        )),
        _ => Err(DataError::type_error(format!(
            "argument of type '{}' is not iterable",
            data.type_name()
        ))),
    }
}

/// The request loop of `_fetch_open_meteo`: up to three attempts. Transient failures are
/// repeated after `delay` (seconds).
pub fn fetch(transport: &dyn Transport, args: &Arguments, delay: &dyn Fn(u64)) -> Result<Response> {
    for attempt in 1..=3 {
        let answer = eos_requests::get(transport, URL, args).and_then(|response| {
            response.raise_for_status()?;
            Ok(response)
        });
        let error = match answer {
            Ok(response) => return Ok(response),
            Err(e) => e,
        };
        let status = error.response().map(|r| r.status_code);
        if attempt == 3 || !matches!(status, None | Some(429 | 500 | 502 | 503 | 504)) {
            eos_log::error!(
                MODULE,
                "Failed to fetch weather for local pvforecast: {}",
                error.told()
            );
            break;
        }
        eos_log::warning!(
            MODULE,
            "Open-Meteo request attempt {attempt}/3 failed for local pvforecast: {}",
            error.told()
        );
        delay(2 * attempt);
    }
    Err(DataError::runtime(
        "Failed to fetch weather from Open-Meteo API",
    ))
}

fn check_fields(raw: &Dict) -> Result<()> {
    if raw.iter().len() > 1024
        || raw
            .iter()
            .any(|(key, _)| key.as_str_like().is_none_or(|k| k.len() > 512))
    {
        return Err(DataError::not_supported(
            "Too many or oversized Open-Meteo fields",
        ));
    }
    Ok(())
}

fn times(raw: &Dict) -> Result<Vec<i64>> {
    check_fields(raw)?;
    let v = raw.get_str("time").ok_or_else(|| DataError::key("time"))?;
    let Value::List(stamps) = v else {
        return Err(DataError::type_error(format!(
            "'{}' object is not iterable",
            v.type_name()
        )));
    };
    if stamps.is_empty() {
        return Err(DataError::type_error(
            "Cannot convert tz-naive timestamps, use tz_localize to localize",
        ));
    }
    bounds(stamps.len(), 1)?;
    let mut offset = None;
    let mut times = Vec::with_capacity(stamps.len());
    for stamp in stamps {
        let text = match stamp {
            Value::Str(t) if t.len() <= 128 => t.clone(),
            Value::None | Value::Bool(_) | Value::Float(_) | Value::Int(_) => stamp.str(),
            _ => return Err(DataError::value("Invalid Open-Meteo timestamp")),
        };
        let parsed = parsing::parse(&text, &Default::default())
            .map_err(|e| foreign::unread("A time of Open-Meteo", stamp, e))?;
        let parsing::Value::DateTime(dt) = parsed else {
            return Err(DataError::value("Expected a time, got a duration"));
        };
        let zone = dt.offset()?;
        if offset.replace(zone).is_some_and(|prev| prev != zone) {
            return Err(DataError::value(
                "Tz-aware datetime.datetime cannot be converted to datetime64 unless utc=True",
            ));
        }
        let us = instant_us(&dt)?;
        if times.last().is_some_and(|prev| *prev >= us) {
            return Err(DataError::value(
                "Expected increasing Open-Meteo timestamps",
            ));
        }
        times.push(us);
    }
    crate::index(&times)?;
    Ok(times)
}

fn numeric(value: &Value) -> f64 {
    match value {
        Value::Bool(v) => f64::from(*v),
        Value::Str(s) if s.len() <= 128 => s.trim().parse().unwrap_or(f64::NAN),
        other => number(other).unwrap_or(f64::NAN),
    }
}

/// Average the ensemble members present for this variable, skipping NaN per row.
fn members(raw: &Dict, name: &str, n: usize) -> Result<Option<Vec<f64>>> {
    let prefix = format!("{name}_");
    let mut sum = vec![0.0; n];
    let mut count = vec![0_u32; n];
    let mut matched = false;
    for (key, column) in raw.iter() {
        if !key
            .as_str_like()
            .is_some_and(|key| key == name || key.starts_with(&prefix))
        {
            continue;
        }
        matched = true;
        if let Value::List(items) = column
            && items.len() != n
        {
            return Err(DataError::value(format!(
                "Length of values ({}) does not match length of index ({n})",
                items.len()
            )));
        }
        let scalar = numeric(column);
        for (i, (total, c)) in sum.iter_mut().zip(&mut count).enumerate() {
            let v = if let Value::List(items) = column {
                numeric(&items[i])
            } else {
                scalar
            };
            if !v.is_nan() {
                *total += v;
                *c += 1;
            }
        }
    }
    if !matched {
        return Ok(None);
    }
    for (v, c) in sum.iter_mut().zip(count) {
        *v /= f64::from(c);
    }
    Ok(Some(sum))
}

fn interpolate(source: &[i64], values: &[f64], target: &[i64], fallback: f64) -> Result<Vec<f64>> {
    let (x, y): (Vec<_>, Vec<_>) = source
        .iter()
        .zip(values)
        .filter(|(_, v)| !v.is_nan())
        .map(|(&t, &v)| (t as f64, v))
        .unzip();
    if x.is_empty() {
        return Ok(vec![fallback; target.len()]);
    }
    let query: Vec<_> = target.iter().map(|&t| t as f64).collect();
    np::interp_array(&query, &x, &y).map_err(|e| DataError::value(e.to_string()))
}

/// `_snow_weather`: snow in cm at each PV row.
#[derive(Clone, Debug)]
pub struct Snow {
    /// Snowfall during the preceding interval.
    pub fall: Vec<f64>,
    /// Ground snow depth.
    pub depth: Vec<f64>,
}

fn snow_weather(data: &Dict, index: &[i64], minutes: i64) -> Result<Snow> {
    let zero = || Snow {
        fall: vec![0.0; index.len()],
        depth: vec![0.0; index.len()],
    };
    let raw = match data.get_str("hourly") {
        Some(Value::Dict(raw)) if raw.get_str("time").is_some() => raw,
        _ => {
            eos_log::warning!(
                MODULE,
                "Open-Meteo response carries no hourly snow data; local pvforecast assumes \
                 snow-free modules."
            );
            return Ok(zero());
        }
    };
    let hours = times(raw)?;
    let (Some(fall), Some(depth)) = (
        members(raw, "snowfall", hours.len())?,
        members(raw, "snow_depth", hours.len())?,
    ) else {
        eos_log::warning!(
            MODULE,
            "Open-Meteo response is missing snowfall or snow_depth; local pvforecast assumes \
             snow-free modules."
        );
        return Ok(zero());
    };
    let fall = index
        .iter()
        .map(|t| {
            let i = hours.partition_point(|h| h < t);
            py::max(0.0, fall.get(i).copied().unwrap_or(0.0)) / (60.0 / minutes as f64)
        })
        .collect();
    let filled = interpolate(&hours, &depth, &hours, 0.0)?;
    let depth = interpolate(&hours, &filled, index, 0.0)?
        .into_iter()
        .map(|v| py::max(0.0, v * 100.0))
        .collect();
    Ok(Snow { fall, depth })
}

/// The UTC frame of `_weather_frame` before shifting interval labels.
#[derive(Debug)]
pub struct Weather {
    /// Interval end times.
    pub times: Vec<i64>,
    /// Columns ordered as in [VARIABLES].
    pub columns: [Vec<f64>; 6],
    /// Present only when snow modelling is enabled.
    pub snow: Option<Snow>,
}

/// `_fill_irradiance_gaps`: zero at night, interpolation of up to an hour by day. Return
/// the rows whose irradiance is unknown. They hold zero for the calculation only.
pub fn fill_irradiance_gaps(
    s: &Settings,
    weather: &mut Weather,
    elevation: &[f64],
) -> Result<Vec<bool>> {
    let Weather { times, columns, .. } = weather;
    if elevation.len() != times.len() {
        return Err(DataError::value("Solar elevation length mismatch"));
    }
    let longest = (HOUR_MINUTES / s.minutes) as usize;
    let mut unknown = vec![false; times.len()];
    for values in &mut columns[3..] {
        for (v, &elevation) in values.iter_mut().zip(elevation) {
            if v.is_nan() && elevation <= 0.0 {
                *v = 0.0;
            }
        }
        if !values.iter().any(|v| v.is_nan()) {
            continue;
        }
        let filled = interpolate(times, values, times, 0.0)?;
        let mut row = 0;
        for gap in values.chunk_by_mut(|a, b| a.is_nan() == b.is_nan()) {
            let rows = row..row + gap.len();
            row = rows.end;
            if !gap[0].is_nan() {
                continue;
            }
            if gap.len() <= longest && rows.start > 0 && rows.end < times.len() {
                gap.copy_from_slice(&filled[rows]);
            } else {
                gap.fill(0.0);
                unknown[rows].fill(true);
            }
        }
    }
    Ok(unknown)
}

/// Parse an Open-Meteo answer. Only complete, strictly increasing time axes are accepted.
pub fn weather_frame(s: &Settings, data: &Value) -> Result<Weather> {
    let Value::Dict(data) = data else {
        return Err(DataError::type_error("Expected an Open-Meteo object"));
    };
    let raw = data
        .get_str(s.block())
        .ok_or_else(|| DataError::key(s.block()))?;
    let Value::Dict(raw) = raw else {
        return Err(DataError::type_error(format!(
            "'{}' object is not subscriptable",
            raw.type_name()
        )));
    };
    let times = times(raw)?;
    let mut columns = std::array::from_fn(|_| Vec::new());
    for (i, name) in VARIABLES.iter().enumerate() {
        let mut v = members(raw, name, times.len())?
            .ok_or_else(|| DataError::value(format!("Open-Meteo response is missing '{name}'")))?;
        if i < 3 {
            v = interpolate(&times, &v, &times, [15.0, f64::NAN, 1.0][i])?;
        }
        if i >= 2 {
            // A missing irradiance stays NaN, see `fill_irradiance_gaps`.
            for x in v.iter_mut().filter(|x| **x < 0.0) {
                *x = 0.0;
            }
        }
        columns[i] = v;
    }
    let snow = s
        .snow
        .then(|| snow_weather(data, &times, s.minutes))
        .transpose()?;
    Ok(Weather {
        times,
        columns,
        snow,
    })
}
