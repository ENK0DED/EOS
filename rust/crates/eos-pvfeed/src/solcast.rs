//! prediction/pvforecastsolcast.py. Solcast rooftop forecasts.
use super::*;
use eos_data::foreign::Skipped;
use eos_numeric::py;
use eos_requests::{Transport, url::quote};
use eos_time::{datetime::Units, timedelta::Num};
/// PVForecastSolcast.provider_id.
pub const ID: &str = "PVForecastSolcast";
const MODULE: &str = "prediction.pvforecastsolcast";
/// Configuration paths used by predictionabc.cache_request.
pub const CACHE_PATHS: &[&str] = &["pvforecast/solcast"];
/// Inputs for one registered rooftop site.
pub struct SolcastInputs<'a> {
    /// Validated PVForecastCommonSettings.
    pub settings: &'a ModelInstance,
    /// Location zone.
    pub zone: Option<&'a str>,
}
/// _period_minutes. Accept PT with optional hours then minutes, and a final newline.
pub fn period_minutes(s: &str) -> Result<i64> {
    let Some(rest) = s.strip_prefix("PT") else {
        return Ok(0);
    };
    let rest = rest.strip_suffix('\n').unwrap_or(rest);
    let mut n = 0i64;
    let mut hours = 0i64;
    let mut digits = false;
    let mut seen = false;
    let mut iter = rest.chars().peekable();
    while let Some(c) = iter.next() {
        if let Some(d) = pystr::decimal_value(c) {
            n = n
                .checked_mul(10)
                .and_then(|v| v.checked_add(i64::from(d)))
                .ok_or_else(limit)?;
            digits = true;
        } else if c == 'H' && digits && !seen {
            hours = n.checked_mul(60).ok_or_else(limit)?;
            n = 0;
            digits = false;
            seen = true;
        } else if c == 'M' && digits && iter.peek().is_none() {
            return hours.checked_add(n).ok_or_else(limit);
        } else {
            return Ok(0);
        }
    }
    Ok(if digits { 0 } else { hours })
}
/// Extract an interval start and its rounded watts. Skip missing or invalid dates.
fn parse_row(index: usize, row: &Value, skipped: &mut Skipped) -> Result<Option<(DateTime, f64)>> {
    let mut estimate = field(row, "pv_estimate");
    if matches!(estimate, Value::None) {
        estimate = field(row, "pv_estimate_period")
    }
    let stamp = field(row, "period_end");
    if matches!(estimate, Value::None) || matches!(stamp, Value::None) {
        return Ok(None);
    }
    let end = match date(stamp, None) {
        Ok(end) => end,
        Err(e) => {
            skipped.entry(index, stamp, &e);
            return Ok(None);
        }
    };
    let minutes = period_minutes(text(row, "period"))?;
    if minutes > 5_300_000 {
        return Err(limit());
    }
    let dt = if minutes == 0 {
        end
    } else {
        end.subtract(&Units {
            minutes: Num::Int(minutes),
            ..Default::default()
        })?
    };
    Ok(Some((dt, py::round_digits(power(estimate)? * 1000., 1))))
}
/// The damaged entries of one answer.
fn skipped() -> Skipped {
    Skipped::new(
        eos_log::Level::Warning,
        MODULE,
        "Solcast: skipping unparseable period_end",
    )
}
/// _extract_values: the start and the mean power of each forecast entry.
fn extract_values(body: &Value, mut skipped: Skipped) -> Result<Vec<(DateTime, f64)>> {
    let entries = field(body, "forecasts");
    if !truth(entries) {
        return Ok(vec![]);
    }
    rows(entries)?
        .iter()
        .enumerate()
        .filter_map(|(index, row)| parse_row(index, row, &mut skipped).transpose())
        .collect()
}
/// Fetch the site's 72 hour forecast.
pub fn update(
    seq: &mut DataSequence,
    i: &SolcastInputs<'_>,
    t: &dyn Transport,
) -> Result<DateTime> {
    apply(seq, &forecast(i, t)?)?;
    datetime(Input::None, i.zone)
}

/// Return the cacheable Solcast response. An answer without values is an error, so that
/// it is not cached.
pub fn forecast(i: &SolcastInputs<'_>, t: &dyn Transport) -> Result<Value> {
    let settings = section(i.settings, "solcast")?;
    let key = text(settings, "api_key");
    let site = text(settings, "site_id");
    if key.is_empty() || site.is_empty() {
        return Err(DataError::value(
            "PVForecastSolcast requires api_key and site_id",
        ));
    }
    let url = format!(
        "https://api.solcast.com.au/rooftop_sites/{}/forecasts?format=json&hours=72",
        quote(site, "")
    );
    let response = request_logged(
        t,
        &url,
        &[
            ("Authorization", &format!("Bearer {key}")),
            ("Accept", "application/json"),
        ],
        30,
        None,
        &Failure {
            module: MODULE,
            message: "Failed to fetch pvforecast from Solcast",
            error: "Failed to fetch pvforecast from Solcast API",
        },
    )?;
    let answer = response.json().map_err(http_error)?;
    if extract_values(&answer, skipped())?.is_empty() {
        return Err(DataError::value(
            "The answer of the Solcast API holds no PV forecast values.",
        ));
    }
    Ok(answer)
}

/// Apply a cached or freshly fetched response, whose damaged entries [`forecast`] named. A failed conversion writes nothing.
pub fn apply(seq: &mut DataSequence, body: &Value) -> Result<()> {
    for (dt, w) in extract_values(body, skipped().read_before())? {
        write(seq, &dt, w, w)?
    }
    Ok(())
}
