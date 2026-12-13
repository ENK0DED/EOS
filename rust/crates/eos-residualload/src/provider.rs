//! Published prices, ETS fallback and residual-load replacement (elecpriceresidualload.py).
use crate::{
    cache::{atomic, read},
    cal::{Day, HOUR, iso_utc, local_day},
    core::{BASIS_VERSION, QUANTILES, local_day_hours},
    engine::{ForecastOutcome, ResidualLoadEngine},
    frame::Series,
};
use eos_data::{
    DataError, Result,
    sequence::{DataSequence, SeriesQuery},
    series::{Column, Series as DataSeries},
    timestamp::{DbTimestamp, datetime_in, datetime_utc, floor_div, instant_us, to_local},
};
use eos_pricefeed::{
    elecpriceabc::{KEYS, PriceInputs},
    elecpriceenergycharts::{self as ec, EnergyChartsElecPrice},
    elecpricesmard as sm,
    priceabc::{self, MAX_SLOTS, US_PER_SECOND, resolution_seconds},
};
use eos_pydantic::value::ModelInstance;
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
        || primary.as_ref().is_err_and(|e| e.class == "NotSupported")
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
    let Ok(other) = ec::request_forecast(&mut fallback, start, transport) else {
        return primary;
    };
    if other.unit.split_whitespace().collect::<String>() != "EUR/MWh"
        || other.price.len() != other.unix_seconds.len()
    {
        return primary;
    }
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

// WAITING (eos-pricefeed): update_from and its helpers are crate-private.
// Keep the inherited fetch decision and bounded ETS tail here until exported.
fn base_update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    energy: &ModelInstance,
    transport: &dyn Transport,
) -> Result<()> {
    let start = inputs
        .start
        .ok_or_else(|| DataError::value("Start DateTime not set: None"))?;
    let past = shift(start, -35)?;
    let mut first = Some(&past);
    let mut gross_start = instant_us(start)?;
    let mut highest = inputs
        .state
        .highest_orig_datetime
        .as_ref()
        .map(instant_us)
        .transpose()?;
    if let Some(last) = highest {
        let raw = sequence.key_to_raw_series(
            KEYS.raw,
            None,
            Some(&datetime_utc(gross_start.max(last + US_PER_SECOND))?),
            true,
        )?;
        let from = instant_us(&past)?;
        let history: Vec<_> = raw
            .index
            .iter()
            .copied()
            .filter(|&t| t >= from && t < gross_start)
            .collect();
        if history.len() as i64 > 336 * (3600 / resolution_seconds(&history))
            && !inputs.force_update
        {
            let source = &raw.index[..raw.index.partition_point(|t| *t <= last)];
            let now = datetime_in(context::now_us(), inputs.timezone)?;
            first = if ec::complete(&now, last, ec::coverage_resolution_seconds(source))? {
                None
            } else {
                Some(start)
            };
        }
    }
    if let Some(first) = first {
        let date = to_local(first)?.to_date_string()?;
        let fetched = request_forecast(inputs, energy, Some(&date), transport)
            .and_then(|p| ec::parse_data(&p, inputs.timezone))
            .and_then(|s| {
                let Some((&from, &last)) = s.index.first().zip(s.index.last()) else {
                    return Err(DataError::value(
                        "No Energy-Charts electricity price data available",
                    ));
                };
                if s.len() > MAX_SLOTS || last - from > MAX_SLOTS as i64 * 3600 * US_PER_SECOND {
                    return Err(bad_span());
                }
                write_raw(sequence, &s)?;
                inputs.state.highest_orig_datetime = Some(to_local(&datetime_utc(last)?)?);
                highest = Some(last);
                gross_start = from;
                Ok(())
            });
        if highest.is_none() || fetched.as_ref().is_err_and(|e| e.class == "NotSupported") {
            fetched?
        }
    }
    let last =
        highest.ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let raw = sequence.key_to_raw_series(
        KEYS.raw,
        None,
        Some(&datetime_utc(last + US_PER_SECOND)?),
        true,
    )?;
    let res = resolution_seconds(&raw.index);
    let step = res * US_PER_SECOND;
    let end = datetime_utc(last)?;
    // WAITING (eos-data): resampling includes the next stored record in its grid.
    let until = sequence
        .db_next_timestamp(DbTimestamp::from_datetime(&end)?)?
        .map_or(last, DbTimestamp::instant);
    if let Some(min) = sequence.min_datetime()?
        && (until - instant_us(&min)?) / step > MAX_SLOTS as i64 + 1
    {
        return Err(bad_span());
    }
    let history = sequence
        .key_to_array(
            KEYS.raw,
            &SeriesQuery {
                end: Some(end),
                interval: Some(priceabc::duration_of_seconds(&res.to_string())?),
                fill_method: Some("linear".into()),
                ..Default::default()
            },
        )?
        .as_floats();
    let n = needed(inputs, last, res)?;
    if n > 0 {
        let values = priceabc::predict(&history, n, 3600 / res)?;
        let index = (1..=n).map(|i| last + i * step).collect();
        write_raw(
            sequence,
            &DataSeries::new(None, index, Column::Float(values)),
        )?;
    }
    priceabc::store_gross_series(
        sequence,
        &KEYS,
        inputs.fees.as_deref_mut(),
        Some(&datetime_utc(gross_start)?),
        Some(&datetime_utc(last + n.max(0) * step + US_PER_SECOND)?),
    )
}

// WAITING (eos-data): bound the number of records shifted by interleaved inserts.
fn write_raw(sequence: &mut DataSequence, series: &DataSeries) -> Result<()> {
    if let Some(last) = sequence.max_datetime()? {
        let bound = instant_us(&last)?;
        let mut shifts = 0;
        for &t in series.index.iter().take_while(|&&t| t < bound) {
            if sequence.position_at(&datetime_utc(t)?)?.is_none() {
                let rows = sequence.records()?;
                shifts += rows.len()
                    - rows.partition_point(|r| {
                        r.date_time()
                            .and_then(|d| instant_us(d).ok())
                            .is_some_and(|us| us < t)
                    });
                if shifts > 4_000_000 {
                    return Err(bad_span());
                }
            }
        }
    }
    sequence.key_from_series(KEYS.raw, series)
}

/// Replace only finite prices, repeating each hourly price on the native slot grid.
pub fn replace_slots(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    highest: i64,
    res: i64,
    point: &Series,
) -> Result<bool> {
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
        return Ok(false);
    };
    write_raw(sequence, &eos_pricefeed::elecpriceabc::series(prices))?;
    priceabc::store_gross_series(
        sequence,
        &KEYS,
        inputs.fees.as_deref_mut(),
        Some(&datetime_utc(first)?),
        Some(&datetime_utc(last + US_PER_SECOND)?),
    )?;
    Ok(true)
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
    if !replace_slots(sequence, p, last, res, &out.forecast.point)? {
        return Ok(Some("model has no prices for the forecast period".into()));
    }
    atomic(
        &inputs.engine.cache.folder.join("uncertainty.json"),
        uncertainty(&out).to_string().as_bytes(),
    )
    .map_err(|e| DataError::new(e.class, e.message))?;
    Ok(None)
}

// WAITING (eos-data provider)
/// Run the base provider first. A model failure retains ETS and returns the log reason.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut ResidualLoadInputs<'_, '_>,
    transport: &dyn Transport,
) -> Result<Option<String>> {
    let path = inputs.engine.cache.folder.join("uncertainty.json");
    if read(&path, 1 << 20)
        .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
        .is_none_or(|v| v["model_basis"] != BASIS_VERSION)
    {
        let _ = std::fs::remove_file(path);
    }
    base_update(sequence, inputs.prices, inputs.energy_charts, transport)?;
    Ok(apply_model(ResidualLoadEngine::forecast, sequence, inputs)
        .unwrap_or_else(|e| Some(format!("{}: {}", e.class, e.py_str()))))
}

#[cfg(test)]
#[path = "../tests/replay/mod.rs"]
mod replay;
