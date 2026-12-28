//! prediction/pvforecastpvnode.py. Saved sites and inline geometry.
use super::*;
use eos_data::foreign::Skipped;
use eos_numeric::py;
use eos_pydantic::value::Dict;
use eos_requests::{Transport, url::quote};
/// PVForecastPVNode.provider_id.
pub const ID: &str = "PVForecastPVNode";
const MODULE: &str = "prediction.pvforecastpvnode";
/// Configuration paths used by predictionabc.cache_request.
pub const CACHE_PATHS: &[&str] = &[
    "general/latitude",
    "general/longitude",
    "general/timezone",
    "pvforecast/planes",
    "pvforecast/pvnode",
];
/// _inline_body, with incomplete strings omitted and north at zero degrees.
pub fn inline_body(i: &PlaneInputs<'_>) -> Result<Value> {
    let (Some(lat), Some(lon)) = (i.latitude, i.longitude) else {
        return Err(DataError::value(
            "PVForecastPVNode inline mode needs general.latitude/longitude (or set pvforecast.pvnode.site_id)",
        ));
    };
    let mut strings = Vec::new();
    for plane in i.planes()? {
        if let (Value::Float(tilt), Value::Float(az), Value::Float(peak)) = (
            field(plane, "surface_tilt"),
            field(plane, "surface_azimuth"),
            field(plane, "peakpower"),
        ) {
            strings.push(Value::Dict(Dict::from_str_pairs(vec![
                ("slope".into(), (*tilt).into()),
                ("orientation".into(), (*az).into()),
                ("power_kw".into(), (*peak).into()),
            ])));
        }
    }
    if strings.is_empty() {
        return Err(DataError::value(
            "PVForecastPVNode inline mode needs at least one pvforecast.planes entry with peakpower, surface_tilt and surface_azimuth",
        ));
    }
    Ok(Value::Dict(Dict::from_str_pairs(vec![
        ("latitude".into(), lat.into()),
        ("longitude".into(), lon.into()),
        ("strings".into(), Value::List(strings)),
    ])))
}
/// The damaged entries of one answer.
fn skipped() -> Skipped {
    Skipped::new(
        eos_log::Level::Warning,
        MODULE,
        "pvnode: skipping unparseable timestamp",
    )
}
/// _extract_values. PVNode converts missing night readings to zero.
fn extract_values(
    body: &Value,
    zone: Option<&str>,
    mut skipped: Skipped,
) -> Result<Vec<(DateTime, f64)>> {
    let tz = text(body, "timezone");
    if tz.len() > 256 {
        return Err(limit());
    }
    let tz = TzArg::Name(
        if tz.is_empty() {
            zone.unwrap_or("None")
        } else {
            tz
        }
        .into(),
    );
    let array = if matches!(body, Value::List(_)) {
        body
    } else {
        let Some(v) = ["values", "forecasts", "data", "forecast"]
            .iter()
            .map(|k| field(body, k))
            .find(|x| matches!(x, Value::List(_)))
        else {
            return Ok(vec![]);
        };
        v
    };
    let mut values = vec![];
    for (index, row) in rows(array)?.iter().enumerate() {
        let stamp = ["timestamp", "time", "ts", "ts_utc"]
            .iter()
            .map(|k| field(row, k))
            .find(|v| truth(v))
            .unwrap_or_else(|| field(row, "datetime"));
        if matches!(stamp, Value::None) {
            continue;
        }
        let watts = ["pv_power", "power_w", "power", "watts"]
            .iter()
            .map(|k| field(row, k))
            .find(|v| !matches!(v, Value::None))
            .map_or(Ok(0.), power)?;
        match wall_time(stamp, &tz) {
            Ok(dt) => values.push((dt, py::round_digits(watts, 1))),
            Err(e) => skipped.entry(index, stamp, &e),
        }
    }
    Ok(values)
}
/// Fetch one site forecast.
pub fn update(seq: &mut DataSequence, i: &PlaneInputs<'_>, t: &dyn Transport) -> Result<DateTime> {
    let body = forecast(i, t)?;
    apply(seq, &body, i.zone)?;
    datetime(Input::None, i.zone)
}

/// Fetch an inline or saved site, returning the cacheable JSON response. An answer
/// without values is an error, so that it is not cached.
pub fn forecast(i: &PlaneInputs<'_>, t: &dyn Transport) -> Result<Value> {
    let settings = section(i.settings, "pvnode")?;
    let key = text(settings, "api_key");
    if key.is_empty() {
        return Err(DataError::value(
            "PVForecastPVNode requires pvforecast.pvnode.api_key",
        ));
    }
    let auth = format!("Bearer {key}");
    let mut headers = vec![
        ("Authorization", auth.as_str()),
        ("Accept", "application/json"),
    ];
    let site = pystr::strip(text(settings, "site_id"));
    let (path, body) = if site.is_empty() {
        headers.push(("Content-Type", "application/json"));
        ("inline".into(), Some(inline_body(i)?))
    } else {
        (quote(site, ""), None)
    };
    let days = field(settings, "forecast_days").str();
    let url = format!("https://api.pvnode.com/v2/forecast/{path}?forecast_days={days}");
    let response = request_logged(
        t,
        &url,
        &headers,
        30,
        body,
        &Failure {
            module: MODULE,
            message: "Failed to fetch pvforecast from pvnode",
            error: "Failed to fetch pvforecast from pvnode API",
        },
    )?;
    let answer = response.json().map_err(http_error)?;
    if extract_values(&answer, i.zone, skipped())?.is_empty() {
        return Err(DataError::value(
            "The answer of the pvnode API holds no PV forecast values.",
        ));
    }
    Ok(answer)
}

/// Apply a cached or freshly fetched site response, whose damaged entries [`forecast`] named.
pub fn apply(seq: &mut DataSequence, body: &Value, zone: Option<&str>) -> Result<()> {
    for (dt, w) in extract_values(body, zone, skipped().read_before())? {
        write(seq, &dt, w, w)?
    }
    Ok(())
}
