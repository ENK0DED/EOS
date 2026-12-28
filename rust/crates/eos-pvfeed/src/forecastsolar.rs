//! prediction/pvforecastforecastsolar.py. Integrate each plane before combining it.
use super::*;
use eos_data::foreign::Skipped;
use eos_numeric::py;
use eos_requests::{Arguments, Response, Seconds, Timeout, Transport};
use eos_time::{datetime::Units, timedelta::Num};
use std::collections::{BTreeMap, BTreeSet};
/// PVForecastForecastSolar.provider_id.
pub const ID: &str = "PVForecastForecastSolar";
const MODULE: &str = "prediction.pvforecastforecastsolar";
/// Configuration paths used by predictionabc.cache_request.
pub const CACHE_PATHS: &[&str] = &[
    "general/latitude",
    "general/longitude",
    "general/timezone",
    "pvforecast/planes",
    "pvforecast/forecastsolar",
];
const STEP: i64 = 900;
/// UTC slot start in seconds to mean watts.
pub type Slots = BTreeMap<i64, f64>;

/// Integrate one local day. A gap exceeding an hour interrupts coverage.
pub fn integrate(start: i64, end: i64, samples: &BTreeMap<i64, f64>) -> Result<Slots> {
    if end < start
        || end.abs_diff(start) > 172800
        || samples.len() > MAX_ROWS
        || start < -62135596800
        || end > 253402300800
    {
        return Err(limit());
    }
    let mut segments = vec![];
    if samples.len() >= 2 {
        let mut previous = None;
        for (&time, &w) in samples {
            if time < start || time > end {
                return Err(limit());
            }
            if let Some((left, p)) = previous {
                if time - left <= 3600 && f64::is_finite(p) && w.is_finite() {
                    segments.push((left, time, p, w))
                }
            } else if w == 0. {
                segments.push((start, time, 0., 0.))
            }
            previous = Some((time, w));
        }
        if let Some((last, 0.)) = previous {
            segments.push((last, end, 0., 0.))
        }
    }
    let mut slots = Slots::new();
    for slot in (start..end).step_by(STEP as usize) {
        let mut energy = 0.;
        let mut covered = 0;
        for &(left, right, p, q) in &segments {
            let a = slot.max(left);
            let b = (slot + STEP).min(right);
            if b <= a {
                continue;
            }
            let slope = (q - p) / (right - left) as f64;
            energy += (p + slope * ((a + b) as f64 / 2. - left as f64)) * (b - a) as f64;
            covered += b - a;
        }
        slots.insert(
            slot,
            if covered == STEP {
                energy / STEP as f64
            } else {
                f64::NAN
            },
        );
    }
    Ok(slots)
}
/// _interval_power: group by local calendar day, replacing repeated instants.
pub fn interval_power(watts: &Value, timezone: &Value, zone: Option<&str>) -> Result<Slots> {
    let tz = if !truth(timezone) {
        TzArg::Name(zone.unwrap_or("None").into())
    } else if let Value::Str(name) = timezone {
        if name.len() > 256 {
            return Err(limit());
        }
        TzArg::Name(name.clone())
    } else if let Some(offset) = number(timezone) {
        TzArg::Hours(Num::Float(offset))
    } else {
        return Ok(Slots::new());
    };
    let mut days = BTreeMap::new();
    let entries = object(watts, "items")?;
    if entries.iter().count() > MAX_ROWS {
        return Err(limit());
    }
    let mut skipped = Skipped::new(
        eos_log::Level::Warning,
        MODULE,
        "Forecast.Solar: skipping unparseable timestamp",
    );
    for (index, (k, v)) in entries.iter().enumerate() {
        let dt = match wall_time(k, &tz).and_then(|d| Ok(d.in_timezone(&tz)?)) {
            Ok(dt) => dt,
            Err(e) => {
                skipped.entry(index, k, &e);
                continue;
            }
        };
        let w = power(v)
            .ok()
            .filter(|x| x.is_finite() && *x >= 0.)
            .unwrap_or(f64::NAN);
        let day = dt.start_of("day")?;
        let start = day.timestamp()? as i64;
        let (_, samples) = days.entry(start).or_insert_with(|| (day, BTreeMap::new()));
        samples.insert(dt.timestamp()? as i64, w);
        if days.len() > 90 {
            return Err(limit());
        }
    }
    let mut slots = Slots::new();
    for (start, (day, samples)) in days {
        let end = day
            .add(&Units {
                days: Num::Int(1),
                ..Default::default()
            })?
            .timestamp()? as i64;
        slots.extend(integrate(start, end, &samples)?);
        if slots.len() > MAX_ROWS {
            return Err(limit());
        }
    }
    Ok(slots)
}
fn parse(body: &Value, zone: Option<&str>) -> Result<Slots> {
    let data = object(body, "get")?;
    let mut timezone = &Value::None;
    if let Some(m) = data.get(&"message".into()) {
        object(m, "get")?;
        let info = field(m, "info");
        if truth(info) {
            object(info, "get")?;
            timezone = field(info, "timezone")
        }
    }
    let result = field(body, "result");
    if truth(result) {
        object(result, "get")?;
    }
    let watts = field(result, "watts");
    if !truth(watts) {
        return Ok(Slots::new());
    }
    interval_power(watts, timezone, zone)
}
fn plane_url(i: &PlaneInputs<'_>, plane: &Value) -> Result<String> {
    let (Some(lat), Some(lon)) = (i.latitude, i.longitude) else {
        return Err(DataError::value(
            "PVForecastForecastSolar needs general.latitude/longitude",
        ));
    };
    let get = |k| {
        number(field(plane, k)).ok_or_else(|| {
            DataError::value(concat!(
                "PVForecastForecastSolar needs surface_tilt, surface_azimuth and peakpower ",
                "on each pvforecast.planes entry"
            ))
        })
    };
    let key = text(section(i.settings, "forecastsolar")?, "api_key");
    let prefix = if key.is_empty() {
        String::new()
    } else {
        format!("/{key}")
    };
    let parts = [
        lat,
        lon,
        get("surface_tilt")?,
        get("surface_azimuth")? - 180.,
        get("peakpower")?,
    ]
    .map(pystr::float_repr);
    Ok(format!(
        "https://api.forecast.solar{prefix}/estimate/{}",
        parts.join("/")
    ))
}
/// `_get`: the message of a failure names neither the URL nor the API key in it.
fn get(url: &str, t: &dyn Transport) -> Result<Response> {
    let args = Arguments {
        headers: Some(vec![("Accept".into(), Some("application/json".into()))]),
        timeout: Timeout::both(Seconds::Int(30)),
        ..Default::default()
    };
    let response = eos_requests::request(t, "GET", url, &args)
        .and_then(|r| {
            r.raise_for_status()?;
            Ok(r)
        })
        .map_err(|e| {
            let failure = if e.is_instance("HTTPError") {
                let status = e.response().map(|r| r.status_code.to_string());
                format!("HTTP status {}", status.as_deref().unwrap_or("unknown"))
            } else if e.is_instance("RequestException") {
                e.class().name().into()
            } else {
                return http_error(e);
            };
            eos_log::error!(
                MODULE,
                "Failed to fetch pvforecast from Forecast.Solar: {failure}"
            );
            DataError::runtime(format!(
                "Failed to fetch pvforecast from Forecast.Solar API: {failure}"
            ))
        })?;
    check_body(&response.content)?;
    Ok(response)
}
/// Sum only fully covered slots across the plant.
pub fn forecast(i: &PlaneInputs<'_>, t: &dyn Transport) -> Result<Slots> {
    let planes = i.planes()?;
    if planes.is_empty() {
        return Err(DataError::value(
            "PVForecastForecastSolar needs at least one pvforecast.planes entry",
        ));
    }
    let mut all = vec![];
    let mut times = BTreeSet::new();
    for plane in planes {
        let r = get(&plane_url(i, plane)?, t)?;
        let slots = parse(&r.json().map_err(http_error)?, i.zone)?;
        times.extend(slots.keys().copied());
        if times.len() > MAX_ROWS {
            return Err(limit());
        }
        all.push(slots);
    }
    let summed: Slots = times
        .into_iter()
        .map(|ts| {
            let powers: Vec<_> = all
                .iter()
                .map(|p| p.get(&ts).copied().unwrap_or(f64::NAN))
                .collect();
            (ts, py::sum(&powers))
        })
        .collect();
    if !summed.values().any(|power| power.is_finite()) {
        return Err(DataError::value(
            "The answer of the Forecast.Solar API holds no PV forecast values.",
        ));
    }
    Ok(summed)
}
// WAITING (eos-data provider)
/// Refresh Forecast.Solar.
pub fn update(seq: &mut DataSequence, i: &PlaneInputs<'_>, t: &dyn Transport) -> Result<DateTime> {
    apply(seq, forecast(i, t)?)?;
    datetime(Input::None, i.zone)
}

/// Remove irregular legacy rows, or replace from the first new slot onwards.
pub fn apply(seq: &mut DataSequence, slots: Slots) -> Result<()> {
    if slots.len() > MAX_ROWS {
        return Err(limit());
    }
    if let Some((&first, _)) = slots.first_key_value() {
        let legacy = seq
            .key_to_raw_series(AC, None, None, false)?
            .index
            .iter()
            .any(|us| us % (STEP * 1_000_000) != 0);
        let start = datetime(Input::Int(first), None)?;
        seq.delete_by_datetime((!legacy).then_some(&start), None)?;
    }
    for (stamp, p) in slots {
        write(seq, &datetime(Input::Int(stamp), None)?, p, p)?
    }
    Ok(())
}
