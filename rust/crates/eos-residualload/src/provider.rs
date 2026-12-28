//! Published prices, ETS fallback and residual-load replacement (elecpriceresidualload.py).
use crate::{
    cache::{atomic, read},
    cal::{Day, HOUR, iso_utc, local_day},
    core::{BASIS_VERSION, QUANTILES, local_day_hours},
    engine::{ForecastOutcome, ResidualLoadEngine},
    frame::Series,
};
use eos_coremodel::pyjson;
use eos_data::{
    DataError, Result,
    sequence::DataSequence,
    timestamp::{datetime_in, datetime_utc, floor_div, instant_us},
};
use eos_pricefeed::{
    elecpriceabc::{KEYS, PriceInputs},
    elecpriceenergycharts::{self as ec, EnergyChartsElecPrice},
    elecpricesmard as sm,
    priceabc::{self, MAX_SLOTS, US_PER_SECOND, resolution_seconds},
    training::Extrapolation,
};
use eos_pydantic::value::{Dict, ModelInstance, Value};
use eos_requests::Transport;
use eos_time::{
    context,
    datetime::{DateTime, Units},
    timedelta::Num,
};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

/// Identifier in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceResidualLoad";
const MODULE: &str = "prediction.elecpriceresidualload";
/// Selection by ElecPriceCommonSettings.provider.
pub fn enabled(selected: Option<&str>) -> bool {
    selected == Some(PROVIDER_ID)
}

/// The two service settings and the persistent engine for this data folder.
pub struct ResidualLoadInputs<'a, 'b> {
    /// SMARD settings, metadata, fees and EMS horizon shared with the base provider.
    pub prices: &'a mut PriceInputs<'b>,
    /// Nested Energy-Charts settings, for the bidding zone and request cache.
    pub energy_charts: &'a ModelInstance,
    /// Reused across planning cycles.
    pub engine: &'a mut ResidualLoadEngine,
}

fn shift(day: &DateTime, n: i64) -> Result<DateTime> {
    Ok(day.add(&Units {
        days: Num::Int(n),
        ..Default::default()
    })?)
}
fn seconds(dt: &DateTime) -> Result<i64> {
    Ok(instant_us(dt)? / US_PER_SECOND)
}
fn bad_span() -> DataError {
    DataError::not_supported("residual load price grid exceeds limits")
}

// The two requests catch only requests.RequestException and ValueError.
// DataError carries the exception name after crossing the cache boundary.
fn source_outage(e: &DataError) -> bool {
    e.is_value_error()
        || matches!(
            e.class.as_str(),
            "RequestException"
                | "ConnectionError"
                | "ProxyError"
                | "SSLError"
                | "Timeout"
                | "ConnectTimeout"
                | "ReadTimeout"
                | "HTTPError"
                | "TooManyRedirects"
                | "InvalidURL"
                | "MissingSchema"
                | "InvalidSchema"
                | "InvalidHeader"
                | "InvalidJSONError"
                | "ChunkedEncodingError"
                | "ContentDecodingError"
                | "RetryError"
                | "UnicodeEncodeError"
        )
}

/// Only complete market days may extend the published horizon.
pub fn request_forecast(
    inputs: &mut PriceInputs<'_>,
    energy: &ModelInstance,
    start: Option<&str>,
    transport: &dyn Transport,
) -> Result<EnergyChartsElecPrice> {
    let primary = sm::request_forecast(inputs, start, transport);
    if inputs
        .settings
        .get("filter_id")
        .is_some_and(|v| v.str() != "4169")
        || !matches!(
            inputs.settings.get("region").and_then(|v| v.as_str_like()),
            None | Some("DE" | "DE-LU")
        )
        || energy
            .get("bidding_zone")
            .and_then(|v| v.as_str_like())
            .is_some_and(|z| z != "DE-LU")
        || primary.as_ref().is_err_and(|e| !source_outage(e))
    {
        return primary;
    }
    let mut prices: BTreeMap<i64, f64> = primary
        .as_ref()
        .ok()
        .into_iter()
        .flat_map(|p| p.unix_seconds.iter().copied().zip(p.price.iter().copied()))
        .collect();
    let now = datetime_in(context::now_us(), inputs.timezone)?;
    let today = now.start_of("day")?;
    let limit = seconds(&shift(&today, 2)?)?;
    let expected = if now.n.hour < 14 {
        seconds(&shift(&today, 1)?)?
    } else {
        limit
    };
    if primary.is_ok()
        && (seconds(&today)?..expected)
            .step_by(900)
            .all(|t| prices.contains_key(&t))
    {
        return primary;
    }
    let mut fallback = PriceInputs {
        cache: inputs.cache,
        settings: energy,
        timezone: inputs.timezone,
        start: inputs.start,
        hours: inputs.hours,
        force_update: inputs.force_update,
        fees: None,
        state: inputs.state,
        wait: inputs.wait,
    };
    let answer = ec::request_forecast(&mut fallback, start, transport).and_then(|other| {
        let (stamps, prices) = (other.unix_seconds.len(), other.price.len());
        if other.unit.split_whitespace().collect::<String>() != "EUR/MWh" {
            Err(DataError::value(format!(
                "Unexpected Energy-Charts price unit ({} characters)",
                other.unit.chars().count()
            )))
        } else if stamps != prices {
            Err(DataError::value(format!(
                "zip() argument 2 is {} than argument 1",
                if prices < stamps { "shorter" } else { "longer" }
            )))
        } else {
            Ok(other)
        }
    });
    let other = match answer {
        Ok(other) => other,
        Err(e) if source_outage(&e) => {
            eos_log::warning!(
                MODULE,
                "ElecPriceResidualLoad: Energy-Charts fallback failed ({})",
                e.py_str()
            );
            fallback.state.source.pause(&e);
            return primary;
        }
        Err(e) => return Err(e),
    };
    if other.price.len() > MAX_SLOTS {
        return Err(bad_span());
    }
    let candidates: BTreeMap<_, _> = other
        .unix_seconds
        .into_iter()
        .zip(other.price)
        .filter(|(t, v)| *t < limit && v.is_finite())
        .collect();
    let mut days = BTreeSet::new();
    for &ts in candidates.keys() {
        if !(0..6_912_000_000).contains(&ts) {
            return Err(bad_span());
        }
        let midnight = datetime_in(ts * US_PER_SECOND, inputs.timezone)?.start_of("day")?;
        days.insert(seconds(&midnight)?);
        if days.len() > 512 {
            return Err(bad_span());
        }
    }
    let before = prices.len();
    for day in days {
        let end = seconds(&shift(
            &datetime_in(day * US_PER_SECOND, inputs.timezone)?,
            1,
        )?)?;
        let slots = (day..end).step_by(900);
        if slots
            .clone()
            .all(|t| prices.contains_key(&t) || candidates.contains_key(&t))
        {
            for t in slots {
                if let Some(&v) = candidates.get(&t) {
                    prices.entry(t).or_insert(v);
                }
            }
        }
    }
    if prices.len() == before {
        return primary;
    }
    if prices.len() > MAX_SLOTS {
        return Err(bad_span());
    }
    eos_log::info!(
        MODULE,
        "ElecPriceResidualLoad: Energy-Charts DE-LU filled {} missing SMARD slots",
        prices.len() - before
    );
    let license_info = match primary {
        Ok(p) => format!("{} / {}", p.license_info, other.license_info),
        Err(_) => other.license_info,
    };
    let (unix_seconds, price) = prices.into_iter().unzip();
    Ok(EnergyChartsElecPrice {
        license_info,
        unix_seconds,
        price,
        unit: "EUR/MWh".into(),
        deprecated: false,
    })
}

/// UTC hourly means of nonmissing slots with the maximum observed count, in ct/kWh.
pub fn known_hourly_ct(raw: &Series) -> Series {
    // Series indexes are sorted. Drop missing slots before resampling, as
    // pandas uses a different summation order for groups containing NaNs.
    let mut hours = Vec::new();
    let mut codes = Vec::new();
    let mut slots = Vec::new();
    for (&t, &v) in raw.index.iter().zip(&raw.values) {
        if !v.is_nan() {
            let hour = floor_div(t, HOUR).saturating_mul(HOUR);
            if hours.last() != Some(&hour) {
                hours.push(hour);
            }
            codes.push(hours.len() - 1);
            slots.push(v);
        }
    }
    let (means, counts) = crate::npx::group_mean_sorted(&slots, &codes, hours.len());
    let per_hour = counts.iter().copied().max().unwrap_or(1);
    let (index, values) = hours
        .into_iter()
        .zip(means)
        .zip(counts)
        .filter(|(_, count)| *count == per_hour)
        .map(|((t, v), _)| (t, v * 1e5))
        .unzip();
    Series::new(index, values)
}
/// Look back over at most three distinct market dates, including repeated hours.
pub fn last_complete_local_day(hourly: &Series) -> Option<Day> {
    let days: BTreeSet<_> = hourly.index.iter().copied().map(local_day).collect();
    days.into_iter().rev().take(3).find(|&d| {
        local_day_hours(d)
            .iter()
            .all(|t| hourly.index.binary_search(t).is_ok())
    })
}

fn needed(inputs: &PriceInputs<'_>, highest: i64, res: i64) -> Result<i64> {
    let start = instant_us(
        inputs
            .start
            .ok_or_else(|| DataError::value("Start DateTime not set: None"))?,
    )?;
    let hours = inputs.hours.ok_or_else(|| {
        DataError::type_error("unsupported operand type(s) for *: 'NoneType' and 'int'")
    })?;
    let n = hours
        .saturating_mul(3600 / res)
        .saturating_sub(floor_div(highest - start, res * US_PER_SECOND));
    if n > MAX_SLOTS as i64 {
        return Err(bad_span());
    }
    Ok(n)
}

fn base_update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    energy: &ModelInstance,
    transport: &dyn Transport,
    training: &mut Extrapolation,
) -> Result<()> {
    ec::update_with_training(
        sequence,
        inputs,
        transport,
        |prices, start, transport| request_forecast(prices, energy, start, transport),
        training,
    )
}

/// Replace only finite prices, repeating each hourly price on the native slot grid. Returns
/// how many slots were replaced and the time of the first one.
pub fn replace_slots(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    highest: i64,
    res: i64,
    point: &Series,
) -> Result<Option<(usize, i64)>> {
    if res <= 0 || 3600 % res != 0 {
        return Err(bad_span());
    }
    let n = needed(inputs, highest, res)?;
    let mut prices = BTreeMap::new();
    for i in 1..=n {
        let t = highest
            .checked_add(i * res * US_PER_SECOND)
            .ok_or_else(bad_span)?;
        let hour = floor_div(t, HOUR / 1000)
            .checked_mul(HOUR)
            .ok_or_else(bad_span)?;
        if let Ok(j) = point.index.binary_search(&hour)
            && let Some(&v) = point.values.get(j)
            && v.is_finite()
        {
            prices.insert(t, v / 1e5);
        }
    }
    let Some((&first, &last)) = prices.keys().next().zip(prices.keys().next_back()) else {
        return Ok(None);
    };
    let replaced = prices.len();
    priceabc::write_series(
        sequence,
        KEYS.raw,
        &eos_pricefeed::elecpriceabc::series(prices),
    )?;
    priceabc::store_gross_series(
        sequence,
        &KEYS,
        inputs.fees.as_deref_mut(),
        Some(&datetime_utc(first)?),
        Some(&datetime_utc(last + US_PER_SECOND)?),
    )?;
    Ok(Some((replaced, first)))
}

/// Side output for inspection. The optimization reads only the stored point prices.
pub fn uncertainty(out: &ForecastOutcome) -> Json {
    let fc = &out.forecast;
    let rounded = |v: &f64| v.is_finite().then(|| eos_numeric::py::round_digits(*v, 4));
    let quantiles = out.quantiles.as_ref().map(|q| {
        QUANTILES
            .iter()
            .zip(q)
            .map(|(level, row)| {
                (
                    level.to_string(),
                    json!(row.iter().map(rounded).collect::<Vec<_>>()),
                )
            })
            .collect::<serde_json::Map<_, _>>()
    });
    json!({
        "provider": PROVIDER_ID,
        "unit": "ct/kWh",
        "issued_at": iso_utc(context::now_us().saturating_mul(1000)),
        "model_day": fc.day.iso(),
        "model_month": out.model_month.year_month(),
        "quantile_levels": QUANTILES,
        "hours_utc": fc.point.index.iter().copied().map(iso_utc).collect::<Vec<_>>(),
        "point": fc.point.values.iter().map(rounded).collect::<Vec<_>>(),
        "quantiles": quantiles,
        "reason": out.uncertainty_reason,
        "model_basis": BASIS_VERSION,
        "calibration": out.calibration,
        "revision": out.revision
    })
}

// serde_json uses sorted maps. Restore the insertion order of the three
// Python dictionaries at the file boundary, including json.dumps spacing.
fn sidecar_text(out: &ForecastOutcome) -> Result<String> {
    fn reorder(value: &mut Value, fields: &[&str]) {
        if let Value::Dict(values) = value {
            let mut ordered = Dict::new();
            for &name in fields {
                let key = Value::from(name);
                if let Some(item) = values.remove(&key) {
                    ordered.insert(key, item);
                }
            }
            for (key, item) in std::mem::take(values).into_pairs() {
                ordered.insert(key, item);
            }
            *values = ordered;
        }
    }
    let mut doc = pyjson::loads(&uncertainty(out).to_string()).map_err(DataError::from_core)?;
    reorder(
        &mut doc,
        &[
            "provider",
            "unit",
            "issued_at",
            "model_day",
            "model_month",
            "quantile_levels",
            "hours_utc",
            "point",
            "quantiles",
            "reason",
            "model_basis",
            "calibration",
            "revision",
        ],
    );
    if let Value::Dict(fields) = &mut doc {
        if let Some(calibration) = fields.get_mut(&Value::from("calibration")) {
            reorder(
                calibration,
                &[
                    "method",
                    "window_days",
                    "outward_only",
                    "sample_days",
                    "first_issue",
                    "last_issue",
                    "status",
                    "corrections",
                    "basis_version",
                ],
            );
        }
        if let Some(revision) = fields.get_mut(&Value::from("revision")) {
            reorder(
                revision,
                &[
                    "status",
                    "basis_version",
                    "observed_at",
                    "had_previous",
                    "week",
                ],
            );
        }
    }
    pyjson::dumps(&doc, &Default::default()).map_err(DataError::from_core)
}

fn apply_model(
    forecast: impl FnOnce(
        &mut ResidualLoadEngine,
        Day,
        &Series,
        Day,
    ) -> crate::Result<(Option<ForecastOutcome>, String)>,
    sequence: &mut DataSequence,
    inputs: &mut ResidualLoadInputs<'_, '_>,
) -> Result<Option<String>> {
    let p = &mut inputs.prices;
    let Some(high) = p.state.highest_orig_datetime.as_ref() else {
        return Ok(None);
    };
    let last = instant_us(high)?;
    let raw = sequence.key_to_raw_series(
        KEYS.raw,
        Some(&shift(high, -14)?),
        Some(&datetime_utc(last + US_PER_SECOND)?),
        true,
    )?;
    if raw.is_empty() {
        return Ok(Some("no known prices".into()));
    }
    let res = resolution_seconds(&raw.index);
    if needed(p, last, res).is_ok_and(|slots| slots > 0) {
        // The base provider has already populated the tail. Short histories
        // use the median instead of ETS, so do not claim a specific method.
        inputs.engine.fallback = Some("Base price extrapolation");
    }
    let idx = raw
        .index
        .iter()
        .map(|t| t.checked_mul(1000).ok_or_else(bad_span))
        .collect::<Result<_>>()?;
    let known = known_hourly_ct(&Series::new(idx, raw.values.as_floats()));
    let Some(known_day) = last_complete_local_day(&known) else {
        return Ok(Some("no complete published price day".into()));
    };
    let today = Day(datetime_in(context::now_us(), p.timezone)?.n.ordinal());
    let (out, reason) = forecast(inputs.engine, known_day.plus_days(-1), &known, today)
        .map_err(|e| DataError::new(e.class, e.message))?;
    let Some(out) = out else {
        return Ok(Some(reason));
    };
    if needed(p, last, res)? <= 0 {
        return Ok(None);
    }
    let Some((replaced, first)) = replace_slots(sequence, p, last, res, &out.forecast.point)?
    else {
        return Ok(Some("model has no prices for the forecast period".into()));
    };
    eos_log::info!(
        MODULE,
        "ElecPriceResidualLoad: applied model prices for {replaced} slots from {} \
         (issue day D={}, anchor {:+.2} ct/kWh, model month {})",
        datetime_in(first, p.timezone)?.str()?,
        known_day.plus_days(-1).iso(),
        out.forecast.offset,
        out.model_month.year_month()
    );
    inputs.engine.fallback = (out.model_month != crate::core::month_start(known_day.plus_days(-1)))
        .then_some("Previous month's price model");
    atomic(
        &inputs.engine.cache.folder.join("uncertainty.json"),
        sidecar_text(&out)?.as_bytes(),
    )
    .map_err(|e| DataError::new(e.class, e.message))?;
    Ok(None)
}

/// Run the base provider first. A model failure retains ETS, is logged and returned.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut ResidualLoadInputs<'_, '_>,
    transport: &dyn Transport,
) -> Result<Option<String>> {
    update_with_training(
        sequence,
        inputs,
        transport,
        &mut Extrapolation::default(),
        true,
    )
}

/// Run the price update with a borrowed transport for model refresh as well.
/// One refresh at most per forecast, with the same thirty-minute retry backoff.
pub fn update_foreground(
    sequence: &mut DataSequence,
    inputs: &mut ResidualLoadInputs<'_, '_>,
    transport: &dyn Transport,
) -> Result<Option<String>> {
    update_with_training(
        sequence,
        inputs,
        transport,
        &mut Extrapolation::default(),
        false,
    )
}

/// Apply the configured lookback to the base forecast. A fully published
/// horizon needs neither base extrapolation nor a residual-load model.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &mut ResidualLoadInputs<'_, '_>,
    transport: &dyn Transport,
    training: &mut Extrapolation,
    background: bool,
) -> Result<Option<String>> {
    let path = inputs.engine.cache.folder.join("uncertainty.json");
    if read(&path, 1 << 20)
        .ok()
        .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
        .is_none_or(|v| v["model_basis"] != BASIS_VERSION)
        && let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eos_log::warning!(
            MODULE,
            "ElecPriceResidualLoad: could not retire obsolete uncertainty ({e})"
        );
    }
    base_update(
        sequence,
        inputs.prices,
        inputs.energy_charts,
        transport,
        training,
    )?;
    inputs.engine.fallback = None;
    if training.window().is_none() {
        // The published prices cover the horizon, and no price of the model could be used.
        // The reference asks it all the same and logs why it has no forecast, so only that
        // is found out here.
        let readiness = |engine: &mut ResidualLoadEngine, day, known: &Series, _| {
            engine.readiness(day, known).map(|reason| (None, reason))
        };
        let reason = apply_model(readiness, sequence, inputs)
            .unwrap_or_else(|e| Some(format!("{}: {}", e.class, e.py_str())));
        if let Some(reason) = reason.filter(|reason| reason != "ok") {
            inputs.engine.log_fallback(&reason);
        }
        return Ok(None);
    }
    let wait = inputs.prices.wait;
    let forecast = |engine: &mut ResidualLoadEngine, day, known: &Series, today| {
        if background {
            engine.forecast(day, known, today)
        } else {
            engine.forecast_foreground(day, known, today, transport, &|seconds| {
                wait(seconds.ceil() as u64)
            })
        }
    };
    let reason = apply_model(forecast, sequence, inputs)
        .unwrap_or_else(|e| Some(format!("{}: {}", e.class, e.py_str())));
    if let Some(reason) = &reason {
        inputs.engine.log_fallback(reason);
    }
    Ok(reason)
}

#[cfg(test)]
#[path = "../tests/replay/mod.rs"]
mod replay;
