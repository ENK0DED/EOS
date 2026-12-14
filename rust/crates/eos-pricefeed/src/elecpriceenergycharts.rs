//! `prediction/elecpriceenergycharts.py`: published horizon and native-slot forecast.
use crate::{
    DataError, Result,
    elecpriceabc::*,
    priceabc::{MAX_SLOTS, US_PER_SECOND, resolution_seconds, sorted_unique},
    service::*,
};
use eos_data::{
    sequence::DataSequence,
    series::Series,
    timestamp::{datetime_in, datetime_utc, instant_us, to_local},
};
use eos_pydantic::schema::Type;
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::Input,
    timedelta::Num,
};
use std::collections::BTreeMap;

/// Provider id in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceEnergyCharts";
/// `historic_hours_min` for both day-ahead services.
pub const HISTORIC_HOURS_MIN: i64 = 840;

/// The validated prices used also by the residual-load engine.
pub struct EnergyChartsElecPrice {
    /// Source and licence.
    pub license_info: String,
    /// Interval starts.
    pub unix_seconds: Vec<i64>,
    /// EUR/MWh quotes.
    pub price: Vec<f64>,
    /// Unit supplied by the service.
    pub unit: String,
    /// Service deprecation notice.
    pub deprecated: bool,
}

/// `_validate_data`. The two arrays need not have the same length.
pub fn validate_data(body: &[u8]) -> Result<EnergyChartsElecPrice> {
    let class = required(
        "EnergyChartsElecPrice",
        [
            ("license_info", Type::Str),
            ("unix_seconds", Type::list(Type::Int)),
            ("price", Type::list(Type::Float)),
            ("unit", Type::Str),
            ("deprecated", Type::Bool),
        ],
    );
    let data = validate(body, &class, None)?;
    Ok(EnergyChartsElecPrice {
        license_info: field(&data, "license_info").str(),
        unix_seconds: list(field(&data, "unix_seconds"))
            .iter()
            .map(integer)
            .collect::<Result<_>>()?,
        price: list(field(&data, "price"))
            .iter()
            .map(number)
            .collect::<Result<_>>()?,
        unit: field(&data, "unit").str(),
        deprecated: matches!(
            field(&data, "deprecated"),
            eos_pydantic::value::Value::Bool(true)
        ),
    })
}

/// `_parse_data`: zip to the shorter length and convert EUR/MWh to EUR/Wh.
pub fn parse_data(data: &EnergyChartsElecPrice, zone: &str) -> Result<Series> {
    let mut points = BTreeMap::new();
    for (&stamp, &price) in data.unix_seconds.iter().zip(&data.price) {
        let dt = date(Input::Int(stamp), zone)?;
        points.insert(instant_us(&dt)?, price / 1e6);
    }
    Ok(series(points))
}

/// `_coverage_resolution_seconds`: four matching recent deltas override the median.
pub fn coverage_resolution_seconds(stamps: &[i64]) -> i64 {
    let index = sorted_unique(stamps);
    let Some(last) = index.last() else {
        return 3600;
    };
    let recent =
        &index[index.partition_point(|t| *t < last.saturating_sub(86400 * US_PER_SECOND))..];
    let deltas: Vec<_> = recent
        .windows(2)
        .rev()
        .take(5)
        .filter_map(|pair| match pair {
            [a, b] => Some(b - a),
            _ => None,
        })
        .collect();
    for d in &deltas {
        if *d >= US_PER_SECOND
            && 3600 * US_PER_SECOND % d == 0
            && deltas.iter().filter(|v| *v == d).count() >= 4
        {
            return d / US_PER_SECOND;
        }
    }
    resolution_seconds(recent)
}

/// `_has_complete_published_horizon`: before 14:00 only today is required.
pub fn complete(now: &DateTime, highest: i64, resolution: i64) -> Result<bool> {
    let days = if now.n.hour < 14 { 1 } else { 2 };
    let required = now.start_of("day")?.add(&Units {
        days: Num::Int(days),
        ..Units::default()
    })?;
    Ok(highest.saturating_add(resolution.saturating_mul(US_PER_SECOND)) >= instant_us(&required)?)
}

/// Fetch a validated forecast from Energy-Charts.
pub fn request_forecast(
    inputs: &mut PriceInputs<'_>,
    start_date: Option<&str>,
    transport: &dyn Transport,
) -> Result<EnergyChartsElecPrice> {
    let first = match start_date {
        Some(s) => s.to_owned(),
        None => to_local(&past(inputs.start_time()?)?)?.to_date_string()?,
    };
    let zone = inputs
        .settings
        .get("bidding_zone")
        .and_then(|v| v.as_str_like())
        .unwrap_or("DE-LU");
    let url = format!(
        "https://api.energy-charts.info/price?bzn={zone}&start={first}&end={}",
        inputs.end_date()?
    );
    let args = Arguments {
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(60))),
        ..Arguments::default()
    };
    cached(
        inputs,
        PROVIDER_ID,
        start_date,
        format!("{zone}:{:?}", inputs.hours),
        |inputs| get(transport, &url, &args, inputs.wait),
        validate_data,
    )
}

/// Shared published-price update for Energy-Charts, SMARD and residual load.
pub fn update_from(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    request: impl FnOnce(
        &mut PriceInputs<'_>,
        Option<&str>,
        &dyn Transport,
    ) -> Result<EnergyChartsElecPrice>,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        transport,
        request,
        &mut crate::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    request: impl FnOnce(
        &mut PriceInputs<'_>,
        Option<&str>,
        &dyn Transport,
    ) -> Result<EnergyChartsElecPrice>,
    training: &mut crate::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let now = datetime_in(eos_time::context::now_us(), inputs.timezone)?;
    let start = inputs.start_time()?;
    let mut gross_start = instant_us(start)?;
    let past = past(start)?;
    let mut highest = inputs
        .state
        .highest_orig_datetime
        .as_ref()
        .map(instant_us)
        .transpose()?;
    if let Some(first) = fetch_start(
        sequence,
        KEYS.raw,
        start,
        &past,
        &now,
        highest.filter(|_| !inputs.force_update),
        inputs.hours,
    )? {
        let day = to_local(first)?.to_date_string()?;
        let fetched = request(inputs, Some(&day), transport)
            .and_then(|data| parse_data(&data, inputs.timezone))
            .and_then(|prices| {
                let Some((&from, &last)) = prices.index.first().zip(prices.index.last()) else {
                    return Err(DataError::value(
                        "No Energy-Charts electricity price data available",
                    ));
                };
                // Even at hourly resolution this span cannot fit the history.
                // Reject it before advancing the publication time or writing rows.
                if last.saturating_sub(from) > MAX_SLOTS as i64 * 3600 * US_PER_SECOND {
                    return Err(DataError::not_supported("sparse published price series"));
                }
                let latest = to_local(&datetime_utc(last)?)?;
                store(sequence, &prices)?;
                inputs.state.highest_orig_datetime = Some(latest);
                highest = Some(last);
                gross_start = from;
                Ok(())
            });
        // A port limit must not silently turn a rejected write into a fresh forecast.
        if highest.is_none() || fetched.as_ref().is_err_and(|e| e.class == "NotSupported") {
            fetched?;
        }
    }
    let last =
        highest.ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let source = recent_prices(sequence, KEYS.raw, last)?;
    finish(
        sequence,
        inputs,
        gross_start,
        last,
        resolution_seconds(&source),
        crate::training::Market::Exchange,
        training,
    )
}

/// Refresh the published horizon if needed and extrapolate through the EMS window.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_from(sequence, inputs, transport, request_forecast)
}

/// Cadence needs only the last 96 deltas. Keep a little over four days at
/// hourly resolution, even when years of prices are available.
pub fn recent_prices(sequence: &mut DataSequence, key: &str, last: i64) -> Result<Vec<i64>> {
    Ok(sequence
        .key_to_raw_series(
            key,
            Some(&datetime_utc(last - 96 * 3600 * US_PER_SECOND)?),
            Some(&datetime_utc(last + US_PER_SECOND)?),
            true,
        )?
        .index)
}

/// Select the normal backfill request, a horizon refresh or no request.
/// The provider's fixed bootstrap period is independent of ETS lookback.
pub fn fetch_start<'a>(
    sequence: &mut DataSequence,
    key: &str,
    start: &'a DateTime,
    past: &'a DateTime,
    now: &DateTime,
    highest: Option<i64>,
    hours: Option<i64>,
) -> Result<Option<&'a DateTime>> {
    let Some(last) = highest else {
        return Ok(Some(past));
    };
    let source = recent_prices(sequence, key, last)?;
    let published =
        !source.is_empty() && complete(now, last, coverage_resolution_seconds(&source))?;
    let start_us = instant_us(start)?;
    if published && hours.is_some_and(|h| last - start_us >= h.saturating_mul(3600 * US_PER_SECOND))
    {
        return Ok(None);
    }
    let history = sequence
        .key_to_raw_series(key, Some(past), Some(start), true)?
        .index;
    let threshold = 336 * (3600 / resolution_seconds(&history));
    if history.len() as i64 <= threshold {
        return Ok(Some(past));
    }
    Ok((!published).then_some(start))
}
