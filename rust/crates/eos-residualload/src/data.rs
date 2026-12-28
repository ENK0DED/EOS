//! SMARD and Open-Meteo ingestion (prediction/elecpriceresidualloaddata.py).
use crate::{
    Error, Result,
    cache::{DataCache, MAX_ROWS},
    cal::{DAY, Day, HOUR, Ns},
    core::{Inputs, WEATHER_LEADS, WEATHER_POINTS, WEATHER_VARS, WEATHER_WIDTH, Weather},
    frame::{Frame, Series},
};
use eos_requests::{Arguments, Params, Seconds, Timeout, Transport};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const SMARD: &str = "https://www.smard.de/app/chart_data";
/// Previous ECMWF runs, all twelve locations in one request.
pub const PREVIOUS: &str = "https://previous-runs-api.open-meteo.com/v1/forecast";
/// The order used by the SMARD frame, before conversion to model units.
pub const SERIES: [(&str, i64, &str); 5] = [
    ("price_eur_mwh", 4169, "DE-LU"),
    ("load_mw", 410, "DE"),
    ("wind_on_mw", 4067, "DE"),
    ("wind_off_mw", 1225, "DE"),
    ("pv_mw", 4068, "DE"),
];
/// NaT sorts last and fails the cache's date filter.
pub const NAT: Ns = i64::MAX;

pub(crate) fn valid_time(t: Ns) -> bool {
    (0..80_000 * DAY).contains(&t)
}
fn limit() -> Error {
    Error::new(
        "NotSupported",
        "residual-load data outside supported limits",
    )
}
fn json(bytes: &[u8], max: usize) -> Result<Value> {
    if bytes.len() > max {
        return Err(limit());
    }
    serde_json::from_slice(bytes).map_err(|e| Error::new("JSONDecodeError", e.to_string()))
}
fn array<'a>(obj: &'a Value, key: &str) -> Result<&'a [Value]> {
    obj.get(key)
        .ok_or_else(|| Error::key(format!("'{key}'")))?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::new("TypeError", format!("{key} must be an array")))
}
fn number(v: &Value) -> Result<f64> {
    if v.is_null() {
        return Ok(f64::NAN);
    }
    let x = v
        .as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .or_else(|| v.as_bool().map(|b| if b { 1.0 } else { 0.0 }))
        .ok_or_else(|| Error::value("invalid numeric value"))?;
    if x.abs() > 1e20 {
        return Err(limit());
    }
    Ok(x)
}
/// Fetch with three connection attempts. The caller supplies the delay in seconds.
pub fn http_get(
    transport: &dyn Transport,
    url: &str,
    params: Option<Params>,
    wait: &dyn Fn(f64),
) -> Result<Vec<u8>> {
    let args = Arguments {
        params,
        headers: Some(vec![(
            "User-Agent".into(),
            Some("Akkudoktor-EOS/ElecPriceResidualLoad".into()),
        )]),
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(120))),
        ..Default::default()
    };
    for attempt in 1..=3 {
        match eos_requests::get(transport, url, &args) {
            Ok(resp) => {
                if resp.status_code == 429 {
                    return Err(Error::new(
                        "RateLimited",
                        format!("HTTP 429 from {}", eos_log::address(url)),
                    ));
                }
                resp.raise_for_status()?;
                return Ok(resp.content);
            }
            Err(err) if err.is_instance("Timeout") || err.is_instance("ConnectionError") => {
                wait(f64::from(2 * attempt));
                if attempt == 3 {
                    return Err(err.into());
                }
            }
            Err(err) => return Err(err.into()),
        }
    }
    Err(Error::runtime("HTTP request failed without an error"))
}
/// A weekly response in wire order, keeping null timestamps as NaT.
pub fn parse_smard(bytes: &[u8]) -> Result<Vec<(Ns, f64)>> {
    let doc = json(bytes, 1 << 20)?;
    let rows = array(&doc, "series")?;
    if rows.len() > 4096 {
        return Err(limit());
    }
    if !rows.is_empty()
        && !rows
            .iter()
            .any(|r| r.as_array().is_some_and(|a| a.len() == 2))
    {
        return Err(Error::value("invalid SMARD row width"));
    }
    let mut result = Vec::new();
    for row in rows {
        let fields = row
            .as_array()
            .ok_or_else(|| Error::value("invalid SMARD row"))?;
        if fields.len() > 2 {
            return Err(Error::value("invalid SMARD row width"));
        }
        let ts = match fields.first() {
            None | Some(Value::Null) => NAT,
            Some(v) => {
                let ms = number(v)?;
                if !ms.is_finite() {
                    return Err(Error::value("invalid SMARD timestamp"));
                }
                let t = (ms.trunc() as i64)
                    .checked_mul(1_000_000)
                    .and_then(|n| n.checked_add((ms.fract() * 1e6).round_ties_even() as i64))
                    .ok_or_else(limit)?;
                if !valid_time(t) {
                    return Err(limit());
                }
                t
            }
        };
        result.push((ts, number(fields.get(1).unwrap_or(&Value::Null))?));
    }
    Ok(result)
}
/// Weekly chunks overlapping the start date. Later values replace earlier ones, even nulls.
pub fn fetch_smard_series(
    transport: &dyn Transport,
    column: &str,
    since: Ns,
    wait: &dyn Fn(f64),
) -> Result<Series> {
    let &(_, id, region) = SERIES
        .iter()
        .find(|c| c.0 == column)
        .ok_or_else(|| Error::key(format!("'{column}'")))?;
    let base = format!("{SMARD}/{id}/{region}");
    let doc = json(
        &http_get(transport, &format!("{base}/index_hour.json"), None, wait)?,
        1 << 20,
    )?;
    let mut chunks = vec![];
    for v in array(&doc, "timestamps")? {
        if v.is_null() {
            continue;
        }
        let stamp = v
            .as_i64()
            .ok_or_else(|| Error::value("invalid SMARD timestamp"))?;
        if stamp.checked_mul(1_000_000).ok_or_else(limit)? >= since.saturating_sub(8 * DAY) {
            chunks.push(stamp);
            if chunks.len() > 768 {
                return Err(limit());
            }
        }
    }
    chunks.sort_unstable();
    let mut points = BTreeMap::new();
    let mut total = 0;
    for stamp in chunks {
        let url = format!("{base}/{id}_{region}_hour_{stamp}.json");
        let body = http_get(transport, &url, None, wait)?;
        total += body.len();
        if total > 16 << 20 {
            return Err(limit());
        }
        points.extend(parse_smard(&body)?);
        if points.len() > MAX_ROWS {
            return Err(limit());
        }
    }
    let (index, values) = points.into_iter().unzip();
    Ok(Series::new(index, values))
}
fn union<'a>(indexes: impl Iterator<Item = &'a [Ns]>) -> Result<Vec<Ns>> {
    let mut all = BTreeSet::new();
    for index in indexes {
        all.extend(index.iter().copied());
        if all.len() > MAX_ROWS {
            return Err(limit());
        }
    }
    Ok(all.into_iter().collect())
}
/// All five series aligned by instant on the union of their indexes.
pub fn fetch_smard(transport: &dyn Transport, since: Ns, wait: &dyn Fn(f64)) -> Result<Frame> {
    let series = SERIES
        .iter()
        .map(|(name, _, _)| fetch_smard_series(transport, name, since, wait))
        .collect::<Result<Vec<_>>>()?;
    let index = union(series.iter().map(|s| s.index.as_slice()))?;
    let cols = series.iter().map(|s| s.reindex(&index)).collect();
    Ok(Frame::new(index, cols))
}
/// Ordered query arguments, including the feature order used during training.
pub fn weather_params(start: Day, end: Day) -> Params {
    let coords = |latitude| {
        WEATHER_POINTS
            .iter()
            .map(|&(_, lat, lon)| eos_numeric::pyfmt::float_repr(if latitude { lat } else { lon }))
            .collect::<Vec<_>>()
            .join(",")
    };
    let hourly = WEATHER_LEADS
        .into_iter()
        .flat_map(|k| WEATHER_VARS.map(|v| format!("{v}_previous_day{k}")))
        .collect::<Vec<_>>()
        .join(",");
    Params::pairs([
        ("latitude", coords(true)),
        ("longitude", coords(false)),
        ("start_date", start.iso()),
        ("end_date", end.iso()),
        ("hourly", hourly),
        ("models", "ecmwf_ifs025".into()),
        ("timezone", "UTC".into()),
    ])
}

fn weather_time(v: &Value) -> Result<Ns> {
    let s = v
        .as_str()
        .ok_or_else(|| Error::value("missing weather time"))?;
    if !s.is_ascii() || !matches!(s.len(), 16 | 19 | 17 | 20) {
        return Err(Error::value("invalid weather timestamp"));
    }
    let s = s.strip_suffix('Z').unwrap_or(s);
    let date = Day::parse(&s[..10]).map_err(|_| Error::value("invalid weather timestamp"))?;
    if !matches!(&s[10..11], "T" | " ") || !matches!(&s[13..], ":00" | ":00:00") {
        return Err(Error::value("expected hourly UTC weather"));
    }
    let hour = s[11..13]
        .parse::<i64>()
        .ok()
        .filter(|h| (0..24).contains(h))
        .ok_or_else(|| Error::value("invalid weather hour"))?;
    let t = date
        .epoch_days()
        .checked_mul(DAY)
        .and_then(|x| x.checked_add(hour * HOUR))
        .ok_or_else(limit)?;
    if !valid_time(t) {
        return Err(limit());
    }
    Ok(t)
}
/// Align the twelve locations even when an hour is absent from one of them.
pub fn parse_weather(bytes: &[u8]) -> Result<Weather> {
    let doc = json(bytes, 8 << 20)?;
    let entries = match &doc {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => std::slice::from_ref(&doc),
        _ => return Err(Error::new("TypeError", "invalid weather response")),
    };
    if entries.len() != WEATHER_POINTS.len() {
        return Err(Error::value(format!(
            "Open-Meteo returned {} locations, expected {}",
            entries.len(),
            WEATHER_POINTS.len()
        )));
    }
    let mut times = vec![];
    for e in entries {
        let hourly = e.get("hourly").ok_or_else(|| Error::key("'hourly'"))?;
        let stamps = array(hourly, "time")?;
        if stamps.len() > 2400 {
            return Err(limit());
        }
        let index = stamps
            .iter()
            .map(weather_time)
            .collect::<Result<Vec<_>>>()?;
        times.push(index);
    }
    let index = union(times.iter().map(Vec::as_slice))?;
    if index.len() > 2400 {
        return Err(limit());
    }
    let mut frames: Weather = WEATHER_LEADS
        .into_iter()
        .map(|k| (k, Frame::new(index.clone(), vec![])))
        .collect();
    for (e, stamps) in entries.iter().zip(times) {
        let mut positions = BTreeMap::new();
        for (i, t) in stamps.iter().enumerate() {
            if positions.insert(*t, i).is_some() {
                return Err(Error::value("duplicate weather hour"));
            }
        }
        for (k, frame) in &mut frames {
            for var in WEATHER_VARS {
                let values = array(&e["hourly"], &format!("{var}_previous_day{k}"))?;
                if values.len() != stamps.len() {
                    return Err(Error::value("All arrays must be of the same length"));
                }
                frame.columns.push(
                    index
                        .iter()
                        .map(|t| {
                            positions
                                .get(t)
                                .map_or(Ok(f64::NAN), |&i| number(&values[i]))
                        })
                        .collect::<Result<_>>()?,
                );
            }
        }
    }
    Ok(frames)
}

fn weather_range(
    transport: &dyn Transport,
    mut start: Day,
    end: Day,
    mut old: Option<Weather>,
    cache: Option<&DataCache>,
    wait: &dyn Fn(f64),
) -> Result<Weather> {
    if end.0.saturating_sub(start.0) > 5000 {
        return Err(limit());
    }
    while start <= end {
        let stop = end.min(start.plus_days(91));
        let answer = http_get(transport, PREVIOUS, Some(weather_params(start, stop)), wait)?;
        let mut got = parse_weather(&answer)?;
        for (k, frame) in &mut got {
            if let Some((_, prev)) = old
                .as_ref()
                .and_then(|w| w.iter().find(|(lead, _)| lead == k))
            {
                let cut = frame
                    .index
                    .first()
                    .map_or(0, |t| prev.index.partition_point(|p| p < t));
                if cut + frame.len() > MAX_ROWS {
                    return Err(limit());
                }
                frame.index.splice(..0, prev.index[..cut].iter().copied());
                for (col, p) in frame.columns.iter_mut().zip(&prev.columns) {
                    col.splice(..0, p[..cut].iter().copied());
                }
            }
            if let Some(cache) = cache {
                cache.save_frame(&format!("weather{k}.rl"), frame)?
            }
        }
        old = Some(got);
        if stop < end && cache.is_some() {
            wait(1.75 * (stop.0 - start.0 + 1) as f64 * 60.0 / 300.0)
        }
        start = stop.plus_days(1);
    }
    old.ok_or_else(|| Error::runtime("No weather data requested"))
}
/// Inclusive range in chunks of at most 92 days.
pub fn fetch_weather(
    transport: &dyn Transport,
    start: Day,
    end: Day,
    wait: &dyn Fn(f64),
) -> Result<Weather> {
    if start > end {
        return Err(Error::value("No objects to concatenate"));
    }
    weather_range(transport, start, end, None, None, wait)
}
impl DataCache {
    /// Refresh fourteen days of SMARD data. Missing new cells retain their old values.
    pub fn update_smard(&self, transport: &dyn Transport, wait: &dyn Fn(f64)) -> Result<Frame> {
        let old = self.load_smard().unwrap_or_else(|| Frame::empty(5));
        let start = Day::parse("2024-01-01")?.epoch_days() * DAY;
        let since = old.index.last().map_or(start, |t| t - 14 * DAY);
        let new = fetch_smard(transport, since, wait)?;
        let idx = union([new.index.as_slice(), old.index.as_slice()].into_iter())?;
        let mut merged = new.reindex(&idx);
        for (dst, src) in merged.columns.iter_mut().zip(old.reindex(&idx).columns) {
            for (v, w) in dst.iter_mut().zip(src) {
                if v.is_nan() {
                    *v = w
                }
            }
        }
        let keep: Vec<_> = idx
            .iter()
            .zip(merged.all_na())
            .map(|(&t, empty)| t >= start && t != NAT && !empty)
            .collect();
        let result = merged.filter(&keep);
        self.save_frame("smard.rl", &result)?;
        Ok(result)
    }
    /// Re-fetch ten days and append forecasts through today plus six days.
    pub fn update_weather(
        &self,
        transport: &dyn Transport,
        today: Day,
        wait: &dyn Fn(f64),
    ) -> Result<Weather> {
        let old = self.load_weather();
        let start = if let Some(frames) = &old {
            let last = frames
                .iter()
                .filter_map(|(_, f)| {
                    f.index
                        .iter()
                        .zip(f.all_na())
                        .rev()
                        .find(|(_, empty)| !*empty)
                        .map(|(&t, _)| t)
                })
                .max()
                .ok_or_else(|| Error::value("missing weather history"))?;
            today.min(Day::from_epoch_days(last / DAY)).plus_days(-10)
        } else {
            Day::parse("2024-03-01")?
        };
        weather_range(transport, start, today.plus_days(6), old, Some(self), wait)
    }
}
/// Convert EUR/MWh to ct/kWh, preferring published prices at overlapping instants.
pub fn to_inputs(smard: &Frame, weather: &Weather, known: Option<&Series>) -> Result<Inputs> {
    if smard.columns.len() != 5
        || weather
            .iter()
            .any(|(_, f)| f.columns.len() != WEATHER_WIDTH)
    {
        return Err(Error::value("wrong model input width"));
    }
    let mut price = smard.column(0).dropna();
    for v in &mut price.values {
        *v /= 10.0
    }
    if let Some(known) = known {
        let index = union([price.index.as_slice(), known.index.as_slice()].into_iter())?;
        let values = known
            .reindex(&index)
            .into_iter()
            .zip(price.reindex(&index))
            .map(|(k, p)| if k.is_nan() { p } else { k })
            .collect();
        price = Series::new(index, values);
    }
    Ok(Inputs {
        price,
        meas: Frame::new(smard.index.clone(), smard.columns[1..].to_vec()),
        weather: weather.clone(),
    })
}
