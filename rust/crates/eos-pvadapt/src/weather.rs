//! Open-Meteo inputs, regional transitions and physical frames of prediction/pvakkuadapt.py.

use crate::{
    error::{Error, Result},
    numeric::{clip, clip_upper_opt},
    response::time_index,
    settings::{Config, dict, digest, json_value, object},
    store::Store,
    time::{HOUR, QUARTER, Us, isoformat, parse_instant},
};
use eos_numeric::{np, py};
use eos_pvlib::{
    location::Location,
    prediction::{
        pvakkuadapt::physical_geometry,
        pvforecastakkudoktorlocal::{Weather, plane_power_and_poa},
    },
};
use eos_pydantic::value::Value as Py;
use eos_requests::{Arguments, Params, Seconds, Timeout, Transport, get};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Weather columns in provider order.
pub const VARIABLES: [&str; 6] = [
    "temperature_2m",
    "relative_humidity_2m",
    "wind_speed_10m",
    "shortwave_radiation",
    "diffuse_radiation",
    "direct_normal_irradiance",
];

// Bound containers before the ordered JSON decoder builds Python dictionaries.
// Real replies have three levels (root, weather section, column).
fn check_answer(body: &[u8]) -> Result<()> {
    if body.len() > 4 * 1024 * 1024 {
        return Err(Error::port("Open-Meteo answer exceeds 4 MiB"));
    }
    let root: Value = serde_json::from_slice(body).map_err(|e| Error::value(e.to_string()))?;
    let mut pending = vec![(&root, 0)];
    while let Some((v, depth)) = pending.pop() {
        match v {
            Value::Object(m) if depth < 8 && m.len() <= 256 => {
                pending.extend(m.values().map(|x| (x, depth + 1)));
            }
            Value::Array(a) if depth < 8 && a.len() <= 2048 => {
                pending.extend(a.iter().map(|x| (x, depth + 1)));
            }
            Value::Object(_) | Value::Array(_) => {
                return Err(Error::port("Excessive weather dimensions"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Request interval-end data with the adaptive provider's two historical days.
pub fn request(c: &Config, hours: i64, transport: &dyn Transport) -> Result<Py> {
    request_with_wait(c, hours, transport, &|_| {})
}

/// Retry transient failures with the worker-provided two and four second delays.
pub fn request_with_wait(
    c: &Config,
    hours: i64,
    transport: &dyn Transport,
    wait: &dyn Fn(u64),
) -> Result<Py> {
    let days = c.adaptive["forecast_days"].as_i64().unwrap_or_else(|| {
        if hours == 0 {
            3
        } else {
            (hours.clamp(1, 360) + 23) / 24 + 1
        }
    });
    let mut params = vec![
        ("latitude", eos_time::pystr::float_repr(c.lat)),
        ("longitude", eos_time::pystr::float_repr(c.lon)),
        ("minutely_15", VARIABLES.join(",")),
        ("timezone", "UTC".into()),
        ("wind_speed_unit", "ms".into()),
        ("forecast_days", days.to_string()),
        ("past_days", "2".into()),
        ("models", c.models.join(",")),
    ];
    if c.adaptive["snow_enabled"] == true {
        params.push(("hourly", "snowfall,snow_depth".into()))
    }
    let args = Arguments {
        params: Some(Params::pairs(params)),
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(30))),
        ..Default::default()
    };
    for attempt in 1..=3 {
        if let Ok(response) = get(transport, "https://api.open-meteo.com/v1/forecast", &args) {
            if response.ok() {
                check_answer(&response.content)?;
                let data = response.json().map_err(|e| Error::value(e.to_string()))?;
                if object(&data)?.get_str("minutely_15").is_none() {
                    return Err(Error::value(
                        "Open-Meteo response is missing the 'minutely_15' block",
                    ));
                }
                return Ok(data);
            }
            if !matches!(response.status_code, 429 | 500 | 502 | 503 | 504) {
                break;
            }
        }
        if attempt < 3 {
            wait(attempt * 2);
        }
    }
    Err(Error::runtime(
        "Failed to fetch weather from Open-Meteo API",
    ))
}

/// A bounded set of interval ends and numeric columns.
pub struct Input {
    /// UTC ends of intervals.
    pub ends: Vec<Us>,
    columns: BTreeMap<String, Vec<f64>>,
    altitude: f64,
    pub(crate) digest: String,
}

fn numeric(v: &Py) -> f64 {
    match v {
        Py::Float(f) => *f,
        Py::Int(n) => n.as_i64().map_or(f64::NAN, |x| x as f64),
        Py::Str(s) => s.trim().parse().unwrap_or(f64::NAN),
        Py::Bool(b) => f64::from(*b),
        _ => f64::NAN,
    }
}

impl Input {
    /// Parse and archive the same future subset that PVLearningStore hashes.
    pub fn receive(data: &Py, received: Us, store: &mut Store) -> Result<Self> {
        let data = object(data)?;
        let raw = object(
            data.get_str("minutely_15")
                .ok_or_else(|| Error::value("Missing minutely_15"))?,
        )?;
        let Some(Py::List(times)) = raw.get_str("time") else {
            return Err(Error::value("Missing weather time"));
        };
        if times.len() > 2048 || raw.len() > 256 {
            return Err(Error::port("Excessive weather dimensions"));
        }
        let ends = times
            .iter()
            .map(|t| {
                parse_instant(
                    t.as_str_like()
                        .ok_or_else(|| Error::value("Invalid PV timestamp"))?,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        if crate::series::has_duplicates(&ends) {
            return Err(Error::value(
                "Distinct reference and forecast timestamps required.",
            ));
        }
        let mut subset = Vec::new();
        let mut columns = BTreeMap::new();
        for (key, values) in raw.iter() {
            let name = key
                .as_str_like()
                .filter(|s| s.len() <= 256)
                .ok_or_else(|| Error::value("Invalid weather column"))?;
            let Py::List(values) = values else {
                return Err(Error::value("Expected weather list"));
            };
            if values.len() != ends.len()
                || values
                    .iter()
                    .any(|v| matches!(v, Py::List(_) | Py::Dict(_)))
            {
                return Err(Error::value("Invalid weather column length or type"));
            }
            let future = values
                .iter()
                .zip(&ends)
                .filter(|(_, end)| (received..=received + 48 * HOUR).contains(&(**end - QUARTER)))
                .map(|(v, _)| v.clone())
                .collect();
            subset.push((name.to_owned(), Py::List(future)));
            if name != "time" {
                columns.insert(name.to_owned(), values.iter().map(numeric).collect());
            }
        }
        let subset = dict(subset);
        let units = data
            .get_str("minutely_15_units")
            .cloned()
            .unwrap_or_else(|| dict([]));
        let hash = digest(&dict([
            ("minutely_15".into(), subset.clone()),
            ("units".into(), units.clone()),
        ]))?;
        let elevation = data.get_str("elevation").map(numeric);
        store.archive_weather(
            received,
            &hash,
            &json!({
                "digest": hash,
                "received_at": isoformat(received,0),
                "source_issue_at": null,
                "timestamp_semantics": "interval_end",
                "minutely_15": json_value(&subset)?,
                "units": json_value(&units)?,
                "elevation": elevation
            }),
        )?;
        let altitude = elevation.unwrap_or(200.);
        if !(-500.0..=10000.).contains(&altitude) {
            return Err(Error::port("Invalid weather elevation"));
        }
        Ok(Self {
            ends,
            columns,
            altitude,
            digest: hash,
        })
    }

    /// Coherent regional blend. For a single member, missing variables skip the member.
    pub fn weather_frame(
        &self,
        c: &Config,
        now: Us,
        member: Option<&str>,
    ) -> Result<Option<Frame>> {
        let mut values: [Vec<f64>; 6] = Default::default();
        let mut regional: [Vec<f64>; 6] = Default::default();
        for (j, var) in VARIABLES.into_iter().enumerate() {
            let preferred = format!("{var}_{}", c.regional.as_deref().unwrap_or("None"));
            regional[j] = vec![f64::NAN; self.ends.len()];
            if let Some(name) = member {
                let Some(column) = self.columns.get(&format!("{var}_{name}")).or_else(|| {
                    if c.models.len() == 1 {
                        self.columns.get(var)
                    } else {
                        None
                    }
                }) else {
                    return Ok(None);
                };
                values[j] = column.clone();
                continue;
            }
            if let Some(col) = self.columns.get(&preferred) {
                regional[j] = col.clone()
            }
            let mut members: Vec<_> = self
                .columns
                .iter()
                .filter(|(k, _)| *k == var || k.starts_with(&format!("{var}_")))
                .collect();
            if members.is_empty() {
                return Err(Error::value(format!("Weather missing {var}")));
            }
            if members.len() > 1 && c.regional.is_some() {
                members.retain(|(k, _)| *k != &preferred)
            }
            for (i, _) in self.ends.iter().enumerate() {
                let mut n = 0.;
                let mut sum = 0.;
                for (_, col) in &members {
                    if !col[i].is_nan() {
                        sum += col[i];
                        n += 1.;
                    }
                }
                values[j].push(sum / n);
            }
        }
        let mut weights = Vec::new();
        for (i, &end) in self.ends.iter().enumerate() {
            let lead = (end - QUARTER - now) as f64 / HOUR as f64;
            let w = if !regional.iter().all(|v| v[i].is_finite()) {
                0.
            } else if !values.iter().all(|v| v[i].is_finite()) {
                1.
            } else {
                clip((c.horizon - lead) / py::min(2., c.horizon), 0., 1.)
            };
            weights.push(w);
            for j in 0..6 {
                if w == 1. {
                    values[j][i] = regional[j][i]
                } else if w > 0. {
                    values[j][i] = values[j][i] * (1. - w) + regional[j][i] * w
                }
            }
        }
        for (j, col) in values.iter_mut().enumerate() {
            if j < 3 {
                let mut points: Vec<_> = self
                    .ends
                    .iter()
                    .zip(col.iter())
                    .filter(|(_, v)| !v.is_nan())
                    .map(|(&t, &v)| (t, v))
                    .collect();
                points.sort_by_key(|r| r.0);
                if !points.is_empty() {
                    let (x, y): (Vec<_>, Vec<_>) =
                        points.iter().map(|&(t, v)| (t as f64, v)).unzip();
                    for (&t, v) in self.ends.iter().zip(col.iter_mut()) {
                        if v.is_nan() {
                            *v = np::interp(t as f64, &x, &y)
                        }
                    }
                }
            }
            for v in col {
                if v.is_nan() && (j == 0 || j == 2) {
                    *v = if j == 0 { 15. } else { 1. }
                }
                if j >= 2 {
                    *v = np::maximum(*v, 0.)
                }
            }
        }
        Ok(Some(Frame { values, weights }))
    }

    /// Physical and clear-sky power, including optional learned string profiles.
    pub fn physical_frames(
        &self,
        c: &Config,
        frame: &Frame,
        linke: &[u8; 12],
        profiles: &Value,
    ) -> Result<Physical> {
        if frame.values.iter().any(|v| v.len() != self.ends.len()) {
            return Err(Error::port("Inconsistent weather frame"));
        }
        let loc = Location {
            latitude: c.lat,
            longitude: c.lon,
            altitude: self.altitude,
        };
        let (geometry, clear) = physical_geometry(&time_index(&self.ends)?, &loc, linke)
            .map_err(|e| Error::port(e.to_string()))?;
        let solar = &geometry.solar_position;
        let mut sources = [frame.values.clone(), frame.values.clone()];
        for (i, sky) in clear.iter().enumerate() {
            sources[1][3][i] = sky.ghi;
            sources[1][4][i] = sky.dhi;
            sources[1][5][i] = sky.dni;
        }
        let mut curves = [Vec::new(), Vec::new()];
        for (source, planes) in sources.iter().zip(&mut curves) {
            let weather = Weather {
                temperature_2m: &source[0],
                wind_speed_10m: &source[2],
                shortwave_radiation: &source[3],
                diffuse_radiation: &source[4],
                direct_normal_irradiance: &source[5],
            };
            for (key, plane) in c.keys.iter().zip(&c.planes) {
                let power = plane_power_and_poa(
                    &c.settings,
                    plane,
                    &weather,
                    solar,
                    &geometry.dni_extra,
                    &geometry.airmass_relative,
                );
                let mut curve = Curve {
                    ac: power.ac_power,
                    dc: power.dc_power,
                };
                let profile = &profiles[key]["response"];
                if !profile.is_null() {
                    let invalid = || Error::value("Invalid learned string response.");
                    let response = profile
                        .as_array()
                        .filter(|v| v.len() == 46)
                        .ok_or_else(invalid)?
                        .iter()
                        .map(|v| {
                            v.as_f64()
                                .filter(|f| *f >= 0. && f.is_finite())
                                .ok_or_else(invalid)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    for (i, _) in self.ends.iter().enumerate() {
                        let beam = source[5][i]
                            * np::maximum(0., solar.apparent_zenith[i].to_radians().cos());
                        let fraction = clip(beam / np::maximum(source[3][i], 1.), 0., 1.);
                        let basis = (0..45)
                            .map(|j| {
                                let az = np::maximum(
                                    0.,
                                    1. - (solar.azimuth[i] - (60 + 30 * (j / 5)) as f64).abs()
                                        / 30.,
                                );
                                let el = np::maximum(
                                    0.,
                                    1. - (solar.apparent_elevation[i] - (20 * (j % 5)) as f64)
                                        .abs()
                                        / 20.,
                                );
                                az * el * response[j]
                            })
                            .sum::<f64>();
                        let scale = fraction * basis + (1. - fraction) * response[45];
                        curve.ac[i] *= scale;
                        curve.dc[i] *= scale;
                    }
                }
                for (i, _) in self.ends.iter().enumerate() {
                    curve.ac[i] = clip_upper_opt(curve.ac[i], plane.inverter_paco);
                    if solar.apparent_elevation[i] > 0.
                        && source[3..].iter().any(|col| col[i].is_nan())
                    {
                        curve.ac[i] = f64::NAN;
                        curve.dc[i] = f64::NAN
                    }
                }
                planes.push(curve);
            }
        }
        let [raw, sky] = curves;
        Ok(Physical {
            index: self.ends.iter().map(|end| end - QUARTER).collect(),
            raw,
            sky,
            elevation: solar.apparent_elevation.clone(),
            weight: frame.weights.clone(),
        })
    }
}

/// Weather variables and coherent regional weights.
pub struct Frame {
    /// Columns ordered like VARIABLES.
    pub values: [Vec<f64>; 6],
    /// Regional model contribution.
    pub weights: Vec<f64>,
}

/// AC and DC mean power by interval.
#[derive(Clone, Debug)]
pub struct Curve {
    /// AC watts.
    pub ac: Vec<f64>,
    /// DC watts.
    pub dc: Vec<f64>,
}

/// Forecast and clear-sky curves by physical plane.
pub struct Physical {
    /// UTC interval starts.
    pub index: Vec<Us>,
    /// Raw output.
    pub raw: Vec<Curve>,
    /// Clear-sky output.
    pub sky: Vec<Curve>,
    /// Solar elevation in degrees.
    pub elevation: Vec<f64>,
    /// Regional weight.
    pub weight: Vec<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuse_oversized_and_malformed_replies_before_ordered_decoding() {
        assert!(check_answer(b"{").is_err());
        assert!(check_answer(&[b'['; 1000]).is_err());
        assert!(check_answer(&vec![b' '; 4 * 1024 * 1024 + 1]).is_err());
        assert!(check_answer(json!({"time": vec![0; 2049]}).to_string().as_bytes()).is_err());
        assert!(check_answer(b"[[[[[[[[[]]]]]]]]]").is_err());
    }
}
